use crate::observe;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const DEFAULT_NAMES: [&str; 2] = ["Loopflow Light", "Loopflow Dark"];
const MAX_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ThemeFileSource {
    Personal,
    Ghostty,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChosenThemeFile {
    pub name: String,
    pub source: ThemeFileSource,
    pub text: String,
}

pub(super) fn chosen_files(value: Option<&str>) -> Vec<ChosenThemeFile> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")));
    let ghostty = config.map(|dir| dir.join("ghostty/themes"));
    files(
        value,
        &crate::store::lf_home_dir().join("themes"),
        ghostty.as_deref(),
    )
}

// Mirror ThemeChoice.parse only far enough to know which files to send.
fn names(text: &str) -> Vec<&str> {
    let trim = |c: char| {
        c == '\t' || (c.is_whitespace() && !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}'))
    };
    let text = text.trim_matches(trim);
    let mut light = None;
    let mut dark = None;
    for part in text.split(',').filter(|part| !part.is_empty()) {
        let Some((side, name)) = part
            .trim_start_matches(':')
            .split_once(':')
            .filter(|(_, name)| !name.is_empty())
        else {
            return vec![text];
        };
        match side.trim_matches(trim) {
            "light" => light = Some(name.trim_matches(trim)),
            "dark" => dark = Some(name.trim_matches(trim)),
            _ => return vec![text],
        }
    }
    let mut names: Vec<_> = light.into_iter().chain(dark).collect();
    names.dedup();
    names
}

fn files(value: Option<&str>, personal: &Path, ghostty: Option<&Path>) -> Vec<ChosenThemeFile> {
    let mut names = names(value.unwrap_or_default());
    names.retain(|name| !name.is_empty() && !name.starts_with('.'));
    // Unset and failed sides can both draw a personal override of a default.
    for name in DEFAULT_NAMES {
        if !names.contains(&name) {
            names.push(name);
        }
    }

    // Only open exact directory entries. Send both sources so a malformed
    // personal file can fall through to a built-in or Ghostty on the client.
    let mut files = Vec::new();
    for (dir, source) in [
        (Some(personal), ThemeFileSource::Personal),
        (ghostty, ThemeFileSource::Ghostty),
    ] {
        let Some(dir) = dir else { continue };
        let Ok(entries) = observe::read_dir(dir) else {
            continue;
        };
        files.extend(names.iter().filter_map(|name| {
            let path = entries
                .iter()
                .find(|path| path.file_name() == Some(name.as_ref()))?;
            Some(ChosenThemeFile {
                name: name.to_string(),
                source,
                text: observe::regular_file_text(path, MAX_BYTES).ok()?,
            })
        }));
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn choices_match_the_swift_parser() {
        #[derive(Deserialize)]
        struct Case {
            text: String,
            names: Vec<String>,
        }
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/dto/theme_choices.json"
        ))
        .unwrap();
        for case in cases {
            assert_eq!(names(&case.text), case.names, "{}", case.text);
        }
    }

    #[test]
    fn sends_default_overrides_once_even_without_a_declaration() {
        let catalogue = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../swift/LoopflowDesign/Themes/Catalogue");
        let personal = tempfile::tempdir().unwrap();
        for name in DEFAULT_NAMES {
            assert!(catalogue.join(name).is_file(), "{name}");
            fs::write(personal.path().join(name), "custom").unwrap();
        }
        for value in [
            None,
            Some(""),
            Some("Loopflow Light"),
            Some("light:Folio,dark:Onxy"),
        ] {
            let sent = files(value, personal.path(), None);
            assert_eq!(
                sent.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
                DEFAULT_NAMES
            );
        }
    }

    #[test]
    fn sends_both_sources_once_for_the_selected_name() {
        let personal = tempfile::tempdir().unwrap();
        let ghostty = tempfile::tempdir().unwrap();
        fs::write(personal.path().join("Latte"), "saved").unwrap();
        fs::write(ghostty.path().join("Latte"), "import").unwrap();
        fs::write(ghostty.path().join("Other"), "unselected").unwrap();
        let read = |value| files(Some(value), personal.path(), Some(ghostty.path()));
        let both = read("light:Latte,dark:Latte");
        assert_eq!(both.len(), 2);
        assert!(matches!(both[0].source, ThemeFileSource::Personal));
        assert_eq!(both[0].text, "saved");
        assert!(matches!(both[1].source, ThemeFileSource::Ghostty));
        assert_eq!(both[1].text, "import");
        assert!(read("Loopflow Dark").is_empty());
        fs::write(personal.path().join("Latte"), "edited").unwrap();
        let pair = read("light:Latte,dark:Other");
        assert_eq!(pair[0].text, "edited");
        assert_eq!(pair[2].name, "Other");
    }

    #[test]
    fn sends_only_exact_visible_regular_utf8_files_up_to_the_limit() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("themes");
        fs::create_dir_all(dir.join("Folder")).unwrap();
        let config = home.path().join("config.yaml");
        fs::write(&config, "private").unwrap();
        std::os::unix::fs::symlink(&config, dir.join("Link")).unwrap();
        fs::write(dir.join(".hidden"), "hidden").unwrap();
        fs::write(dir.join("Binary"), [0xff]).unwrap();
        fs::write(dir.join("Max"), vec![b'a'; MAX_BYTES]).unwrap();
        fs::write(dir.join("Huge"), vec![b'a'; MAX_BYTES + 1]).unwrap();
        for name in [
            "../config.yaml",
            config.to_str().unwrap(),
            "Link",
            ".hidden",
            "Folder",
            "Binary",
            "Huge",
            "max",
        ] {
            assert!(files(Some(name), &dir, None).is_empty(), "{name}");
        }
        assert_eq!(files(Some("Max"), &dir, None)[0].text.len(), MAX_BYTES);
    }
}
