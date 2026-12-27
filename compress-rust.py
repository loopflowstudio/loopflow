from pathlib import Path
base=Path('rust/loopflow/src')
page=base/'lf/commands/page'
p=page/'html.rs'
s=p.read_text()
a=s.index('    pub(super) fn attribute(')
b=s.index('    pub(super) fn may_bind_panels',a)
s=s[:a]+'''    pub(super) fn attributes(self) -> impl Iterator<Item = (&'a str, &'a str, Range<usize>)> {
        attributes(self.attrs).map(move |(name, value, range)| {
            (name, value, range.start + self.attrs_start..range.end + self.attrs_start)
        })
    }

    pub(super) fn attribute(self, name: &str) -> Option<(Range<usize>, &'a str)> {
        self.attributes()
            .find(|(attr, _, _)| attr.eq_ignore_ascii_case(name))
            .map(|(_, value, range)| (range, value))
    }

'''+s[b:]
p.write_text(s)
p=page/'images.rs'
s=p.read_text()
s=s.replace('use std::fs::OpenOptions;\nuse std::io::Read;\nuse std::os::unix::fs::OpenOptionsExt;\n','')
s=s.replace('use super::html::{escape_html, tags, Source};','use super::html::{escape_html, tags, unescape_html_attr, Source};\nuse crate::server::page_grant::read_page_file;')
a=s.index('        // A picture')
b=s.index('        if src\n',a)
s=s[:a]+'''        let is_image = site.name.eq_ignore_ascii_case("img");
        if !is_image && !site.name.eq_ignore_ascii_case("source") {
            continue;
        }
        let mut src = None;
        let mut remove = Vec::new();
        for (name, value, range) in tag.attributes() {
            match name.to_ascii_lowercase().as_str() {
                "srcset" => anyhow::bail!("{site} needs a single image source, without srcset"),
                "src" => {
                    src.get_or_insert_with(|| unescape_html_attr(value));
                    remove.push(range);
                }
                "width" | "height" | "data-lf-src" => remove.push(range),
                _ => {}
            }
        }
        if !is_image {
            continue;
        }
        let src = src.as_ref().filter(|s| !s.trim().is_empty())
            .with_context(|| format!("{site} missing src"))?;
'''+s[b:]
a=s.index('        let mut remove = [')
s=s[:a]+s[s.index('        for range in remove',a):]
a=s.index('        let file = OpenOptions')
s=s[:a]+'''        let bytes = read_page_file(&absolute, MAX_BINARY_DATA_BYTES)?;
'''+s[s.index('        let (mime, width',a):]
p.write_text(s)
p=base.parent/'tests/page_tests.rs'
s=p.read_text().replace('height="99" alt="Screenshot">','height="99" alt="Screenshot" SRC="unstamped.png">').replace('        assert!(!html.contains(r#"height="99""#));','        assert!(!html.contains(r#"height="99""#));\n        assert!(!html.contains("unstamped.png"));')
p.write_text(s)
p=base/'server/loopback.rs'
s=p.read_text()
a=s.index('async fn read_file(')
b=s.index('async fn handle_file(',a)
read=s[a:b].replace('async fn read_file(', 'pub(crate) fn read_page_file(').replace('tokio::fs::','std::fs::').replace('.await?', '?').replace('.open(path)\n        ?', '.open(path)?')
s=s[:a]+s[b:]
g=base/'server/page_grant.rs'
t=g.read_text().replace('use std::path::','use std::io::{self, Read};\nuse std::os::unix::fs::OpenOptionsExt;\nuse std::path::',1)
t=t.replace('impl PageActions {',read+'impl PageActions {',1)
g.write_text(t)
s=s.replace('use tokio::io::AsyncReadExt;','use loopflow_execution::journal::request::spawn_blocking;').replace('use super::page_grant::PageActions;', 'use super::page_grant::{read_page_file, PageActions};')
a=s.index('        let bytes = read_file(')
b=s.index('        let token = random_token();',a)
s=s[:a]+'''        let grant = spawn_blocking(move || {
            let bytes = read_page_file(&path, MAX_BULK).map_err(page_error(&path))?;
            Ok::<_, Error>(Arc::new(PageGrant::new(path, &bytes)))
        })
        .await
        .map_err(|error| Error::new(ErrorCode::Unavailable, error.to_string()))??;
'''+s[b:]
s=s.replace('let saved = loopflow_execution::journal::request::spawn_blocking','let saved = spawn_blocking')
s=s.replace('    let Ok(bytes) = read_file(&path, file.limit).await else {','    let limit = file.limit;\n    let Ok(Ok(bytes)) = spawn_blocking(move || read_page_file(&path, limit)).await else {')
a=s.index('        let mut files = HashMap::new();')
b=s.index('    pub(super) fn allows',a)
s=s[:a]+'''        let mut files = HashMap::new();
        let mut uploads = None;
        if let Some(page) = &mut actions {
            let images = std::mem::take(&mut page.images);
            if path.starts_with(&page.directory)
                && page.directory.canonicalize().as_ref().ok() == Some(&page.directory)
            {
                uploads = page.steer.as_ref().map(|_| Arc::new(Semaphore::new(MAX_ATTACHMENTS)));
                for image in images {
                    let absolute = page.directory.join(&image.path);
                    if !image.path.starts_with(scratch::DIRECTORY) || files.contains_key(&absolute) {
                        continue;
                    }
                    let Some(content_type) = image.verified_mime(&page.directory) else {
                        continue;
                    };
                    files.insert(absolute, GrantedFile {
                        sha256: image.sha256,
                        content_type,
                        limit: MAX_BINARY_DATA_BYTES,
                    });
                }
            }
        }
        files.insert(
            path,
            GrantedFile {
                sha256: hex::encode(Sha256::digest(bytes)),
                content_type: content_type.into(),
                limit: MAX_BULK,
            },
        );
        Self { files, actions, uploads }
    }

'''+s[b:]
s=s.replace('page.directory.canonicalize().as_ref().ok()', 'page.directory.canonicalize().ok().as_ref()')
p.write_text(s)
