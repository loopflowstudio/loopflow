//! Retain Review pages with recorded answers, verified captures and the original mtime.
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{ensure, Result};
use base64::prelude::*;
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::read_work_replies_at;
use serde::{Deserialize, Serialize};

use crate::git::scratch::{self, images::StampedImage};
use crate::machine::files;

const WORK_BYTES: u64 = 64 << 20;

pub(super) fn work_dir(home: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
        "invalid Work ID"
    );
    let relative = Path::new("review").join(id);
    scratch::check_directories(home, &relative)?;
    Ok(home.join(relative))
}

pub(super) fn retain_from_checkout(id: &WorkId, checkout: &Path) {
    if let Err(error) = retain(&crate::store::lf_home_dir(), id, checkout) {
        tracing::warn!(%id, %error, "could not retain Review pages");
    }
}

fn retain(home: &Path, work: &WorkId, checkout: &Path) -> Result<()> {
    let pages = scratch::review_page_paths(checkout)?;
    if pages.is_empty() {
        return Ok(());
    }
    let source = files::open_directory(checkout)?;
    let id = work.as_str();
    let root = work_dir(home, id)?;
    std::fs::create_dir_all(&root)?;
    // Merge and pruning can overlap. Include earlier pages absent from this checkout.
    let destination = files::open_directory(&root)?;
    destination.lock()?;
    let replies = work_replies(home, work);
    let (existing, truncated) = scratch::paths(&root)?;
    ensure!(!truncated, "retained page index exceeds scratch scan limit");
    let mut total = 0;
    for path in existing {
        total += root.join(path).symlink_metadata()?.len();
    }
    for path in pages {
        let copy = || -> Result<u64> {
            let previous = match root.join(&path).symlink_metadata() {
                Ok(meta) if meta.is_file() => meta.len(),
                Ok(_) => anyhow::bail!("expected a regular destination"),
                Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
                Err(error) => return Err(error.into()),
            };
            let other = total.saturating_sub(previous);
            let limit = scratch::PAGE_BYTES.min(WORK_BYTES.saturating_sub(other));
            let (html, modified) = scratch::read_review_page(&source, &path)?;
            let Some(html) =
                retain_compiled_page(&source, id, &path, html, limit, replies.as_deref())?
            else {
                return Ok(total);
            };
            files::publish_file(
                &destination,
                &path,
                html.as_bytes(),
                files::Publish::Replace(modified),
            )?;
            Ok(other + html.len() as u64)
        };
        match copy() {
            Ok(size) => total = size,
            Err(error) => {
                tracing::warn!(%id, path = %path.display(), %error, "could not retain Review page")
            }
        }
    }
    crate::observe::invalidate_scratch_pages(&root);
    Ok(())
}

fn work_replies(home: &Path, work: &WorkId) -> Option<Vec<String>> {
    read_work_replies_at(&home.join("loopflow.db"), work)
        .inspect_err(|error| tracing::warn!(%work, %error, "could not read Review replies"))
        .ok()
}

/// Copyable lines for controls with no answer that retention would recognize.
pub fn open_reply_lines(work: &WorkId, checkout: &Path, page: &Path) -> Vec<String> {
    open_reply_lines_at(&crate::store::lf_home_dir(), work, checkout, page)
        .inspect_err(|error| tracing::warn!(%work, path = %page.display(), %error, "could not list Review replies"))
        .unwrap_or_default()
}

fn open_reply_lines_at(
    home: &Path,
    work: &WorkId,
    checkout: &Path,
    page: &Path,
) -> Result<Vec<String>> {
    let Some((html, _)) = crate::observe::review_page(checkout, page)? else {
        return Ok(Vec::new());
    };
    let Some((_, _, stamp)) = compiled_stamp(&html, work.as_str(), page) else {
        return Ok(Vec::new());
    };
    let replies = std::cell::LazyCell::new(|| work_replies(home, work).unwrap_or_default());
    let mut lines = Vec::new();
    let mut remaining = scratch::PAGE_BYTES as usize;
    for control in unambiguous_controls(stamp.controls.as_deref().unwrap_or_default()) {
        if control.latest_answer(&replies).is_none() {
            control.append_reply_lines(&mut lines, &mut remaining)?;
        }
    }
    Ok(lines)
}

#[derive(Deserialize)]
struct Stamp {
    retain: Option<bool>,
    images: Option<Vec<serde_json::Value>>,
    controls: Option<Vec<serde_json::Value>>,
}

#[derive(Deserialize)]
struct Control<'a> {
    kind: &'a str,
    id: &'a str,
    reference: &'a str,
    #[serde(borrow)]
    options: Vec<ControlOption<'a>>,
}

#[derive(Deserialize)]
struct ControlOption<'a> {
    value: &'a str,
    reply: &'a str,
}

#[derive(Serialize)]
struct Answer<'a> {
    kind: &'a str,
    id: &'a str,
    values: Vec<&'a str>,
}

fn recorded_answers<'a>(
    controls: &'a [serde_json::Value],
    replies: &'a [String],
) -> Vec<Answer<'a>> {
    if replies.is_empty() {
        return Vec::new();
    }
    unambiguous_controls(controls)
        .filter_map(|c| c.latest_answer(replies))
        .collect()
}

fn unambiguous_controls(controls: &[serde_json::Value]) -> impl Iterator<Item = Control<'_>> {
    // Replies identify controls by reference. Even a malformed sibling can make it ambiguous.
    let mut counts = HashMap::new();
    for reference in controls.iter().filter_map(|c| c.get("reference")?.as_str()) {
        *counts.entry(reference).or_insert(0) += 1;
    }
    controls
        .iter()
        .filter_map(|entry| Control::deserialize(entry).ok())
        .filter(move |c| !c.reference.is_empty() && counts.get(c.reference) == Some(&1))
}

impl<'a> Control<'a> {
    fn append_reply_lines(&self, lines: &mut Vec<String>, remaining: &mut usize) -> Result<()> {
        let safe = |s: &str| !s.is_empty() && !s.contains(char::is_control);
        if !safe(self.reference) || self.options.iter().any(|o| !safe(o.reply)) {
            return Ok(());
        }

        // A choice repeats its reference for every button. Bound the expansion too.
        let mut push = |reply: &str| -> Result<()> {
            let bytes = self.reference.len() + reply.len();
            ensure!(bytes <= *remaining, "Review reply lines exceed page budget");
            *remaining -= bytes;
            lines.push(format!("{}{reply}", self.reference));
            Ok(())
        };
        match self.kind {
            "choice" => self.options.iter().try_for_each(|o| push(o.reply)),
            "multiselect" if !self.options.is_empty() => {
                let replies: Vec<_> = self.options.iter().map(|o| o.reply).collect();
                push(&replies.join(", "))
            }
            "question" => push("<answer on this line>"),
            _ => Ok(()),
        }
    }

    fn latest_answer(&self, replies: &'a [String]) -> Option<Answer<'a>> {
        for reply in replies.iter().rev() {
            for (offset, reference) in reply.rmatch_indices(self.reference) {
                if offset != 0 && !reply[..offset].ends_with(char::is_whitespace) {
                    continue;
                }
                if let Some(values) = self.values(&reply[offset + reference.len()..]) {
                    return Some(Answer {
                        kind: self.kind,
                        id: self.id,
                        values,
                    });
                }
            }
        }
        None
    }

    fn values(&self, mut text: &'a str) -> Option<Vec<&'a str>> {
        match self.kind {
            "question" => {
                // A queue is one line, optionally followed by action receipts
                // or a Task comment marker.
                static END: LazyLock<regex::Regex> = LazyLock::new(|| {
                    regex::Regex::new(r"[\r\n]| \([0-9]+\) `| \[already ran:| <!-- loopflow-")
                        .expect("question reply boundaries")
                });
                let answer = END.split(text).next()?.trim();
                return (!answer.is_empty()).then(|| vec![answer]);
            }
            "choice" | "multiselect" => {}
            _ => return None,
        }

        // An option can itself contain ", ". Consume the longest whole
        // reply and require a valid option after every list separator.
        let mut values = Vec::new();
        loop {
            let (option, rest) = self
                .options
                .iter()
                .filter_map(|option| {
                    let rest = text.strip_prefix(option.reply)?;
                    let whole = rest.is_empty()
                        || rest.starts_with(", ")
                        || rest.starts_with(char::is_whitespace);
                    (whole && !option.reply.is_empty()).then_some((option, rest))
                })
                .max_by_key(|(option, _)| option.reply.len())?;
            if !values.contains(&option.value) {
                values.push(option.value);
            }
            let Some(rest) = rest.strip_prefix(", ") else {
                break;
            };
            text = rest;
        }
        (self.kind == "multiselect" || values.len() == 1).then_some(values)
    }
}

const TOO_LARGE: &str = "It was too large to keep with this page.";
const MISSING: &str = "Its file was gone when this page was kept.";
const CHANGED: &str = "Its file changed after this page was built.";

#[derive(Serialize)]
struct Retained<'a> {
    unkept: BTreeMap<&'a str, &'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    answers: Option<Vec<Answer<'a>>>,
}

impl Retained<'_> {
    fn marker(&self, comma: &str) -> String {
        let record = serde_json::to_string(self)
            .expect("Review evidence serializes")
            .replace('<', "\\u003c");
        format!(r#""retained":{record}{comma}"#)
    }
}

const START: &str = r#"<script type="application/json" id="lf-page">"#;

fn compiled_stamp<'a>(html: &'a str, id: &str, page: &Path) -> Option<(&'a str, &'a str, Stamp)> {
    let (body, tail) = html.rsplit_once(START)?;
    let (json, _) = tail.split_once("</script>")?;
    let stamp = serde_json::from_str(json)
        .inspect_err(|error| tracing::warn!(%id, path = %page.display(), %error, "invalid Review page stamp"))
        .ok()?;
    Some((body, json, stamp))
}

fn retain_compiled_page(
    source: &File,
    id: &str,
    page: &Path,
    mut html: String,
    limit: u64,
    replies: Option<&[String]>,
) -> Result<Option<String>> {
    let parsed = compiled_stamp(&html, id, page);
    if parsed
        .as_ref()
        .is_some_and(|(_, _, stamp)| stamp.retain == Some(false))
    {
        return Ok(None);
    }
    ensure!(
        html.len() as u64 <= limit,
        "page exceeds {limit} byte budget ({} bytes)",
        html.len()
    );
    let Some((body, json, stamp)) = parsed else {
        return Ok(Some(html));
    };
    let Some(fields) = json.trim_start().strip_prefix('{') else {
        return Ok(Some(html));
    };
    let insert = body.len() + START.len() + json.len() - fields.len();
    let comma = if fields.trim_start().starts_with('}') {
        ""
    } else {
        ","
    };

    let images = stamp.images.unwrap_or_default();
    // Count repeated uses once, then allocate the budget in stamp order.
    static ATTRS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#" width="[0-9]+" height="[0-9]+" data-lf-src="[^"]*""#)
            .expect("image attributes")
    });
    let mut uses = Vec::new();
    let mut counts = HashMap::new();
    if !images.is_empty() {
        for m in ATTRS.find_iter(body) {
            *counts.entry(m.as_str()).or_insert(0usize) += 1;
            uses.push(m);
        }
    }
    let mut captures = Vec::new();
    for entry in images {
        let image = match serde_json::from_value::<StampedImage>(entry) {
            Ok(image) => image,
            Err(error) => {
                tracing::warn!(%id, path = %page.display(), %error, "invalid capture stamp");
                continue;
            }
        };
        let attrs = image.attributes();
        if let Some(count) = counts.remove(attrs.as_str()) {
            captures.push((image, attrs, count));
        }
    }

    // Reserve the worst case once, before spending any bytes on captures.
    let longest = [TOO_LARGE, MISSING, CHANGED]
        .into_iter()
        .max_by_key(|s| s.len())
        .expect("at least one reason");
    let unkept = captures
        .iter()
        .map(|(image, _, _)| (image.src.as_str(), longest))
        .collect();
    let controls = stamp.controls.as_deref().unwrap_or_default();
    let mut retained = Retained {
        unkept,
        answers: replies.map(|texts| recorded_answers(controls, texts)),
    };
    let mut marker = retained.marker(comma);
    if html.len() + marker.len() > limit as usize && retained.answers.is_some() {
        tracing::warn!(%id, path = %page.display(), "no room for retained Review answers");
        retained.answers = None;
        marker = retained.marker(comma);
    }
    let mut size = html.len() + marker.len();
    if size > limit as usize {
        tracing::warn!(%id, path = %page.display(), "no room for retained Review stamp");
        return Ok(Some(html));
    }

    if captures.is_empty() {
        html.insert_str(insert, &marker);
        return Ok(Some(html));
    }

    let mut replacements = HashMap::new();
    for (image, attrs, count) in &captures {
        let available = attrs.len() + (limit as usize - size) / count;
        match inline_attributes(source, image, available) {
            Ok(inline) => {
                size = size - attrs.len() * count + inline.len() * count;
                retained.unkept.remove(image.src.as_str());
                replacements.insert(attrs.as_str(), inline);
            }
            Err((reason, error)) => {
                retained.unkept.insert(image.src.as_str(), reason);
                tracing::warn!(%id, path = %page.display(), capture = %image.path.display(), %error, "could not inline capture")
            }
        }
    }
    let mut output = String::with_capacity(size);
    let mut cursor = 0;
    for m in uses {
        if let Some(inline) = replacements.get(m.as_str()) {
            output.push_str(&html[cursor..m.start()]);
            output.push_str(inline);
            cursor = m.end();
        }
    }
    output.push_str(&html[cursor..insert]);
    output.push_str(&retained.marker(comma));
    output.push_str(&html[insert..]);
    Ok(Some(output))
}

fn inline_attributes(
    source: &File,
    image: &StampedImage,
    available: usize,
) -> Result<String, (&'static str, anyhow::Error)> {
    let (file, meta) = scratch::open_file(source, &image.path).map_err(|e| (MISSING, e))?;
    let mut inline = format!(
        r#"{} src="data:{};base64,"#,
        image.dimension_attributes(),
        image.mime
    );
    // Reserve the closing quote. Each four base64 characters hold three bytes.
    let max_bytes = available.saturating_sub(inline.len() + 1) / 4 * 3;
    let len = meta.len();
    if len > max_bytes as u64 {
        return Err((
            TOO_LARGE,
            anyhow::anyhow!("capture exceeds remaining page budget"),
        ));
    }
    let mut bytes = Vec::new();
    file.take(len + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| (MISSING, e.into()))?;
    if bytes.len() as u64 != len || !image.matches(&bytes) {
        return Err((CHANGED, anyhow::anyhow!("capture does not match stamp")));
    }
    BASE64_STANDARD.encode_string(bytes, &mut inline);
    inline.push('"');
    Ok(inline)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::os::unix::fs::symlink;

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

    fn compiled(images: &[StampedImage]) -> String {
        let mut body = String::new();
        for image in images {
            body.push_str(&format!("<img{}>", image.attributes()));
        }
        let stamp = serde_json::json!({"images": images})
            .to_string()
            .replace('<', "\\u003c");
        format!(r#"{body}<script type="application/json" id="lf-page">{stamp}</script>"#)
    }

    fn stamp(html: &str) -> serde_json::Value {
        let (_, tail) = html.rsplit_once(r#"id="lf-page">"#).unwrap();
        serde_json::from_str(tail.split_once("</script>").unwrap().0).unwrap()
    }

    #[test]
    fn open_replies_skip_unsafe_or_ambiguous_controls_even_without_a_readable_store() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("loopflow.db"), "broken database").unwrap();
        let work = WorkId::new();
        let read = |path: &str| open_reply_lines_at(root, &work, root, Path::new(path));
        let path = ".lf/scratch/review.html";
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        assert!(read(path).unwrap().is_empty());
        let stamp = r#"{"controls":[
            {"kind":"question","id":"a","reference":"Q: ","options":[]},
            {"reference":"Q: "},
            {"kind":"question","id":"b","reference":"bad\nline","options":[]},
            {"kind":"choice","id":"c","reference":"Pick: ","options":[{"value":"x","reply":"\u001b[0m"}]},
            {"kind":"multiselect","id":"d","reference":"None: ","options":[]},
            {"kind":"question","id":"e","reference":"Safe: ","options":[]}
        ]}"#;
        fs::write(&file, format!("{START}{stamp}</script>")).unwrap();
        assert_eq!(read(path).unwrap(), ["Safe: <answer on this line>"]);
        symlink(&file, file.with_file_name("alias.html")).unwrap();
        assert!(read(".lf/scratch/alias.html").is_err());
        fs::copy(&file, root.join("outside.html")).unwrap();
        assert!(read(".lf/scratch/../../outside.html").is_err());
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(scratch::PAGE_BYTES + 1)
            .unwrap();
        assert!(read(path).is_err());
        fs::write(&file, format!("{START}broken</script>")).unwrap();
        assert!(read(path).unwrap().is_empty());
    }

    #[test]
    fn matches_latest_whole_reply_and_keeps_original_button_values() {
        let controls = ["choice", "multiselect"].map(|kind| {
            serde_json::json!({
                "kind": kind, "id": kind, "reference": format!("`qa.html` § QA: {kind}: "),
                "options": [
                    {"reply": "Yes", "value": "Yes"},
                    {"reply": "Yes, later", "value": "Yes,  later"},
                    {"reply": "No", "value": "No"}
                ]
            })
        });
        let replies = [
            "`qa.html` § QA: choice: No".into(),
            "Comment 123 by Reviewer:\n\n(1) `qa.html` § QA: choice: Yes (2) `qa.html` § QA: choice: Yes, later (3) `qa.html` § QA: multiselect: Yes, later, No, No".into(),
            "`qa.html` § QA: choice: No, Yes".into(),
            "`qa.html` § QA: multiselect: Yes, missing".into(),
            "x`qa.html` § QA: choice: No".into(),
            "`qa.html` § Old label: No".into(),
        ];
        let answers = recorded_answers(&controls, &replies);
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0].values, ["Yes,  later"]);
        assert_eq!(answers[1].values, ["Yes,  later", "No"]);
    }

    #[test]
    fn ambiguous_references_are_never_attributed_to_either_control() {
        let first = serde_json::json!({
            "kind": "choice", "id": "one", "reference": "Q: ",
            "options": [{"reply": "Yes", "value": "Yes"}]
        });
        for kind in ["choice", "question"] {
            let other = serde_json::json!({"kind":kind,"id":"two","reference":"Q: ","options":[]});
            assert!(recorded_answers(&[first.clone(), other], &["Q: Yes".into()]).is_empty());
        }
    }

    #[test]
    fn question_ends_before_the_next_item_receipt_or_comment_metadata() {
        let controls = [
            serde_json::json!({"kind":"question","id":"q","reference":"`qa.html` § Reason: ","options":[]}),
        ];
        for end in [
            " (2) `qa.html` § Next: No",
            " [already ran: save]",
            " <!-- loopflow-steer:123 -->",
            "\nMore",
            "\rMore",
            "",
        ] {
            let reply = format!(
                "Comment 123 by Reviewer:\n\n(1) `qa.html` § Reason: Keep (2) buttons{end}"
            );
            assert_eq!(
                recorded_answers(&controls, &[reply])[0].values,
                ["Keep (2) buttons"]
            );
        }
    }

    #[test]
    fn answer_stamp_is_script_safe_and_optional_within_the_budget() {
        let checkout = tempfile::tempdir().unwrap();
        let source = File::open(checkout.path()).unwrap();
        let input = r#"<script type="application/json" id="lf-page">{"controls":[
            {}, ["question","invalid","Unknown: ",[]],
            {"kind":"question","id":"why","reference":"Why: ","options":[]}
        ]}</script>"#;
        let keep = |reply: &str, limit| {
            retain_compiled_page(
                &source,
                "work",
                Path::new("qa.html"),
                input.to_owned(),
                limit,
                Some(&[reply.into()]),
            )
            .unwrap()
            .unwrap()
        };
        let reply = "Why: </script>";
        let html = keep(reply, scratch::PAGE_BYTES);
        assert_eq!(html.matches("</script>").count(), 1);
        assert_eq!(
            stamp(&html)["retained"]["answers"][0]["values"][0],
            "</script>"
        );
        let short = keep(reply, html.len() as u64 - 1);
        assert_eq!(stamp(&short)["retained"], serde_json::json!({"unkept":{}}));
        assert_eq!(
            keep("Accepted 1a and 2a", scratch::PAGE_BYTES),
            short.replace(r#""unkept":{}"#, r#""unkept":{},"answers":[]"#)
        );
    }

    #[test]
    fn compiled_pages_without_captures_still_become_records() {
        let checkout = tempfile::tempdir().unwrap();
        let source = File::open(checkout.path()).unwrap();
        for fields in [r#""images":[]"#, r#""path":"qa.html""#, ""] {
            let html =
                format!(r#"<script type="application/json" id="lf-page"> {{ {fields} }}</script>"#);
            let html = retain_compiled_page(
                &source,
                "work",
                Path::new("qa.html"),
                html,
                scratch::PAGE_BYTES,
                None,
            )
            .unwrap()
            .unwrap();
            assert_eq!(stamp(&html)["retained"], serde_json::json!({"unkept": {}}));
            assert!(html.contains(fields));
        }
    }

    #[test]
    fn reserve_includes_script_safe_reasons_once_per_source() {
        let checkout = tempfile::tempdir().unwrap();
        let source = File::open(checkout.path()).unwrap();
        let src = "a</script>\".png";
        let image = StampedImage::from_bytes(
            src,
            ".lf/scratch/missing.png".into(),
            &BASE64_STANDARD.decode(PNG).unwrap(),
        )
        .unwrap();
        let input = format!("<img{}>{}", image.attributes(), compiled(&[image]));
        let reserve = r#""retained":{"unkept":{"a\u003c/script>\".png":"Its file changed after this page was built."}},"#.len();
        let limit = (input.len() + reserve) as u64;
        let page = Path::new("qa.html");
        let html = retain_compiled_page(&source, "work", page, input.clone(), limit - 1, Some(&[]))
            .unwrap()
            .unwrap();
        assert_eq!(html, input);
        let html = retain_compiled_page(&source, "work", page, html, limit, Some(&[]))
            .unwrap()
            .unwrap();
        assert!(html.len() as u64 <= limit);
        assert_eq!(html.matches("</script>").count(), 1);
        assert_eq!(
            stamp(&html)["retained"]["unkept"][src],
            "Its file was gone when this page was kept."
        );
    }

    #[test]
    fn only_verified_scratch_captures_survive_checkout_removal() {
        let id = WorkId::new();
        let home = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let dir = checkout.path().join(scratch::DIRECTORY);
        let shots = dir.join("screenshots");
        fs::create_dir_all(&shots).unwrap();
        let png = BASE64_STANDARD.decode(PNG).unwrap();
        fs::write(shots.join("a&b.png"), &png).unwrap();
        fs::write(checkout.path().join("outside.png"), &png).unwrap();
        symlink(shots.join("a&b.png"), dir.join("link.png")).unwrap();
        symlink(&shots, dir.join("linked")).unwrap();
        let mut changed = png.clone();
        changed[40] ^= 1;
        fs::write(dir.join("changed.png"), changed).unwrap();
        fs::write(dir.join("bad.png"), b"wrong magic").unwrap();
        let mut images = [
            "bad.png",
            "changed.png",
            "missing.png",
            "link.png",
            "linked/a&b.png",
            "../../outside.png",
            "outside.png",
            "screenshots/a&b.png",
        ]
        .map(|src| {
            let path = if src == "outside.png" {
                PathBuf::from(src)
            } else {
                Path::new(scratch::DIRECTORY).join(src)
            };
            StampedImage::from_bytes(src, path, &png).unwrap()
        });
        use sha2::{Digest, Sha256};
        images[0].sha256 = hex::encode(Sha256::digest(b"wrong magic"));
        let html = compiled(&images).replace(r#""images":["#, r#""images":[{}, "#);
        let page = dir.join("qa.html");
        fs::write(&page, &html).unwrap();
        let modified = page.metadata().unwrap().modified().unwrap();
        retain(home.path(), &id, checkout.path()).unwrap();
        let root = File::open(work_dir(home.path(), id.as_str()).unwrap()).unwrap();
        let read = || scratch::read_review_page(&root, Path::new(".lf/scratch/qa.html")).unwrap();
        let output = read();
        retain(home.path(), &id, checkout.path()).unwrap();
        drop(checkout);
        assert_eq!(read(), output);
        let (html, kept_modified) = output;
        assert_eq!(kept_modified, modified);
        assert_eq!(html.matches("data-lf-src=").count(), 7);
        assert!(html.contains(&format!(r#"src="data:image/png;base64,{PNG}""#)));
        let reasons = &stamp(&html)["retained"]["unkept"];
        assert_eq!(reasons.as_object().unwrap().len(), 7);
        for image in &images[..2] {
            assert_eq!(
                reasons[&image.src],
                "Its file changed after this page was built."
            );
        }
        for image in &images[2..7] {
            assert_eq!(
                reasons[&image.src],
                "Its file was gone when this page was kept."
            );
        }
    }

    fn fill_work_budget(retained: &Path, remaining: u64) {
        fs::create_dir_all(retained).unwrap();
        let used = WORK_BYTES - remaining;
        for offset in (0..used).step_by(scratch::PAGE_BYTES as usize) {
            File::create(retained.join(format!("{offset}.html")))
                .unwrap()
                .set_len((used - offset).min(scratch::PAGE_BYTES))
                .unwrap();
        }
    }

    #[test]
    fn repeated_captures_must_fit_together_and_leave_room_for_a_smaller_sibling() {
        let id = WorkId::new();
        let checkout = tempfile::tempdir().unwrap();
        let dir = checkout.path().join(scratch::DIRECTORY);
        fs::create_dir_all(&dir).unwrap();
        let png = BASE64_STANDARD.decode(PNG).unwrap();
        let jpeg = b"\xff\xd8\xff\xc0\x00\x07\x08\x00\x01\x00\x01\xff\xda\x00\x02\xff\xd9";
        let images = [("a.png", png.as_slice()), ("b.jpg", jpeg.as_slice())].map(|(src, bytes)| {
            fs::write(dir.join(src), bytes).unwrap();
            StampedImage::from_bytes(src, Path::new(scratch::DIRECTORY).join(src), bytes).unwrap()
        });
        let html = format!("<img{}>{}", images[0].attributes(), compiled(&images));
        // Leave room for exactly one PNG. Both uses must be skipped together.
        let room =
            format!(r#"src="data:image/png;base64,{PNG}""#).len() - r#"data-lf-src="a.png""#.len();
        let reserve = Retained {
            unkept: BTreeMap::from([("a.png", CHANGED), ("b.jpg", CHANGED)]),
            answers: Some(vec![]),
        }
        .marker(",");
        let room = room + reserve.len();
        for limit in [scratch::PAGE_BYTES, 1024] {
            let home = tempfile::tempdir().unwrap();
            let retained = work_dir(home.path(), id.as_str())
                .unwrap()
                .join(scratch::DIRECTORY);
            if limit < scratch::PAGE_BYTES {
                fill_work_budget(&retained, limit);
            }
            let input = format!("{html}{}", " ".repeat(limit as usize - room - html.len()));
            fs::write(dir.join("qa.html"), &input).unwrap();
            retain(home.path(), &id, checkout.path()).unwrap();
            let output = fs::read_to_string(retained.join("qa.html")).unwrap();
            assert_eq!(output.matches("data-lf-src=").count(), 2);
            assert_eq!(
                stamp(&output)["retained"]["unkept"],
                serde_json::json!({"a.png": "It was too large to keep with this page."})
            );
            assert!(output.contains(&format!(
                "src=\"data:image/jpeg;base64,{}\"",
                BASE64_STANDARD.encode(jpeg)
            )));
            assert!(output.len() <= limit as usize);
        }
    }

    #[test]
    fn review_evidence_survives_checkout_removal_and_refreshes_atomically() {
        let id = WorkId::new();
        let home = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let path = ".lf/scratch/demo/qa.html";
        let page = checkout.path().join(path);
        fs::create_dir_all(page.parent().unwrap()).unwrap();
        fs::write(&page, "first").unwrap();
        fs::write(page.with_extension("page.html"), "source").unwrap();
        symlink(&page, page.with_file_name("alias.html")).unwrap();
        File::create(page.with_file_name("large.html"))
            .unwrap()
            .set_len(scratch::PAGE_BYTES + 1)
            .unwrap();
        let refresh = || retain(home.path(), &id, checkout.path()).unwrap();
        refresh();
        let root = work_dir(home.path(), id.as_str()).unwrap();
        let first = File::open(root.join(path)).unwrap();
        let html = "<img src=\"data:image/png;base64,AAAA\">";
        fs::write(&page, html).unwrap();
        let modified = page.metadata().unwrap().modified().unwrap();
        refresh();
        refresh();
        drop(checkout);
        assert_eq!(io::read_to_string(first).unwrap(), "first");
        assert_eq!(
            scratch::paths(&root).unwrap(),
            (vec![path.to_owned()], false)
        );
        assert_eq!(
            scratch::read_review_page(&File::open(root).unwrap(), Path::new(path)).unwrap(),
            (html.to_owned(), modified)
        );
    }

    #[test]
    fn regenerable_pages_skip_retention_even_when_the_work_budget_is_full() {
        let id = WorkId::new();
        let home = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let dir = checkout.path().join(scratch::DIRECTORY);
        let kept = work_dir(home.path(), id.as_str())
            .unwrap()
            .join(scratch::DIRECTORY);
        let catalog = "screenshots/catalog/index.html";
        fs::create_dir_all(dir.join("screenshots/catalog")).unwrap();
        let html = format!(r#"{START}{{"retain":false}}</script>"#);
        fs::write(dir.join(catalog), &html).unwrap();
        let png = BASE64_STANDARD.decode(PNG).unwrap();
        fs::write(dir.join("qa.png"), &png).unwrap();
        let image =
            StampedImage::from_bytes("qa.png", Path::new(scratch::DIRECTORY).join("qa.png"), &png)
                .unwrap();
        fs::write(dir.join("qa.html"), compiled(&[image])).unwrap();
        retain(home.path(), &id, checkout.path()).unwrap();
        assert!(!kept.join(catalog).exists());
        let qa = fs::read_to_string(kept.join("qa.html")).unwrap();
        assert!(qa.contains(PNG));

        let source = File::open(checkout.path()).unwrap();
        assert!(retain_compiled_page(
            &source,
            id.as_str(),
            Path::new(catalog),
            html.clone(),
            0,
            None
        )
        .unwrap()
        .is_none());
        fill_work_budget(&kept, qa.len() as u64);
        fs::write(dir.join("qa.html"), html).unwrap();
        retain(home.path(), &id, checkout.path()).unwrap();
        assert_eq!(fs::read_to_string(kept.join("qa.html")).unwrap(), qa);
        assert!(!kept.join(catalog).exists());
    }

    #[test]
    fn review_evidence_counts_earlier_pages_against_the_work_limit() {
        let id = WorkId::new();
        let home = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let root = work_dir(home.path(), id.as_str()).unwrap();
        let retained = root.join(scratch::DIRECTORY);
        let source = checkout.path().join(scratch::DIRECTORY);
        fill_work_budget(&retained, 0);
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("new.html"), "over budget").unwrap();
        retain(home.path(), &id, checkout.path()).unwrap();
        assert!(!retained.join("new.html").exists());
        fs::write(source.join("0.html"), "replacement").unwrap();
        retain(home.path(), &id, checkout.path()).unwrap();
        assert_eq!(
            fs::read_to_string(retained.join("new.html")).unwrap(),
            "over budget"
        );
    }

    #[test]
    fn review_evidence_rejects_escapes_and_links() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let scratch = root.join(scratch::DIRECTORY);
        fs::create_dir_all(&scratch).unwrap();
        fs::write(root.join("outside.html"), "private").unwrap();
        symlink(root, scratch.join("link")).unwrap();
        symlink(root.join("outside.html"), scratch.join("alias.html")).unwrap();
        symlink(root, root.join("review")).unwrap();
        assert!(work_dir(root, "work").is_err());
        for id in ["", "../bad", "bad/child", "a.b"] {
            assert!(work_dir(&scratch, id).is_err());
        }
        for path in [
            "outside.html",
            ".lf/scratch/../../outside.html",
            ".lf/scratch/link/outside.html",
            ".lf/scratch/alias.html",
        ] {
            assert!(
                scratch::read_review_page(&File::open(root).unwrap(), Path::new(path)).is_err()
            );
        }
    }
}
