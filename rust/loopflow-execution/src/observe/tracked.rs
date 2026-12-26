//! A path's membership in the worktree index. Cache Git's answer under the
//! same index stamp when the on-disk layout needs Git's interpretation.
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::Path;
use std::process::{Command, Output};

use super::{read, restored, Answer, Fact};

const FOLD_CASE: bool = cfg!(any(target_os = "macos", windows));

pub(crate) fn tracked(index: Option<&Path>, repo: &Path, relative: &Path) -> io::Result<bool> {
    let Some(index) = index else {
        return result(super::git(repo, &["ls-files", "--", &pathspec(relative)?])?);
    };
    let Answer::Tracked(answer) =
        read(Fact::GitTracked(index.into(), repo.into(), relative.into()))
    else {
        unreachable!("index observation returns path membership")
    };
    restored(answer)
}

fn pathspec(relative: &Path) -> io::Result<String> {
    let magic = if FOLD_CASE {
        ":(literal,icase)"
    } else {
        ":(literal)"
    };
    let name = relative
        .to_str()
        .ok_or_else(|| io::Error::other("non-UTF8 index path"))?;
    Ok(format!("{magic}{name}"))
}

fn result(output: Output) -> io::Result<bool> {
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(!output.stdout.is_empty())
}

pub(super) fn observe(index: &Path, repo: &Path, relative: &Path) -> io::Result<bool> {
    match File::open(index) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Ok(file) if ordinary_layout(index).unwrap_or(false) => {
            if let Ok(found) = scan(file, relative.as_os_str().as_encoded_bytes()) {
                return Ok(found);
            }
        }
        _ => {}
    }
    let spec = pathspec(relative)?;
    super::record_spawn();
    result(
        Command::new("git")
            .current_dir(repo)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args(["ls-files", "--", &spec])
            .output()?,
    )
}

fn ordinary_layout(index: &Path) -> io::Result<bool> {
    let dir = index.parent().expect("worktree index has a directory");
    for entry in fs::read_dir(dir)? {
        if entry?
            .file_name()
            .as_encoded_bytes()
            .starts_with(b"sharedindex.")
        {
            return Ok(false);
        }
    }
    let common = match fs::read_to_string(dir.join("commondir")) {
        Ok(relative) => dir.join(relative.trim_end_matches(['\r', '\n'])),
        Err(error) if error.kind() == io::ErrorKind::NotFound => dir.to_owned(),
        Err(error) => return Err(error),
    };
    // SHA-256 entries have a different fixed header size.
    Ok(!fs::read_to_string(common.join("config"))?
        .to_ascii_lowercase()
        .contains("objectformat"))
}

fn scan(file: File, wanted: &[u8]) -> io::Result<bool> {
    let invalid = || io::Error::other("unsupported Git index");
    let size = file.metadata()?.len();
    let mut input = BufReader::new(file);
    let mut header = [0; 12];
    input.read_exact(&mut header)?;
    if &header[..7] != b"DIRC\0\0\0" || !matches!(header[7], 2 | 3) {
        return Err(invalid());
    }
    let count = u32::from_be_bytes(header[8..].try_into().expect("four count bytes"));
    // At least 64 bytes per entry, plus a trailing SHA-1 checksum.
    let mut remaining = size.checked_sub(32).ok_or_else(invalid)?;
    let mut entry = [0; 62];
    let mut name = Vec::new();
    let sorted = !FOLD_CASE || !wanted.iter().any(u8::is_ascii_uppercase);
    for left in (0..count).rev() {
        input.read_exact(&mut entry)?;
        let flags = u16::from_be_bytes([entry[60], entry[61]]);
        let len = usize::from(flags & 0xfff);
        if len == 0 || len == 0xfff || entry[26..28] == [0x40, 0] {
            return Err(invalid()); // split index, long path or sparse directory
        }
        let extended = flags & 0x4000 != 0;
        if extended {
            input.read_exact(&mut [0; 2])?;
        }
        let fixed = if extended { 64 } else { 62 };
        let bytes = (fixed + len + 1).next_multiple_of(8);
        remaining = remaining.checked_sub(bytes as u64).ok_or_else(invalid)?;
        if remaining < u64::from(left) * 64 {
            return Err(invalid());
        }
        name.resize(bytes - fixed, 0);
        input.read_exact(&mut name)?;
        if name[len..].iter().any(|&byte| byte != 0) || name[..len].contains(&0) {
            return Err(invalid());
        }
        let path = &name[..len];
        if path == wanted || (FOLD_CASE && path.eq_ignore_ascii_case(wanted)) {
            return Ok(true);
        }
        // Uppercase variants sort before the all-lowercase spelling.
        if sorted && path > wanted {
            return Ok(false);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use crate::{
        git::is_path_tracked,
        observe::{thread_spawns, Cache},
    };
    use std::{path::Path, process::Command, sync::Arc};
    const NAME: &str = ".lf/config.local.yaml";

    fn git(repo: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    }

    #[test]
    fn index_changes_invalidate_membership_and_git_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let sub = root.join("sub");
        std::fs::create_dir_all(sub.join(".lf")).unwrap();
        std::fs::write(sub.join(NAME), "agent: pi").unwrap();
        let cache = Arc::new(Cache::default());
        let tracked = || cache.read_once(|| is_path_tracked(&sub, Path::new(NAME)).unwrap());
        assert!(!tracked());
        git(root, &["init"]);
        assert!(!tracked());
        let before = thread_spawns();
        git(&sub, &["add", "-N", NAME]);
        assert!(tracked());
        git(&sub, &["add", NAME]);
        assert!(tracked());
        git(&sub, &["rm", "--cached", NAME]);
        assert!(!tracked());
        assert_eq!(thread_spawns(), before);
        git(&sub, &["add", NAME]);
        git(root, &["update-index", "--index-version=4"]);
        assert!(tracked());
        assert!(tracked());
        assert_eq!(thread_spawns(), before + 1);
        git(root, &["update-index", "--index-version=2"]);
        git(root, &["update-index", "--split-index"]);
        assert!(tracked());
        assert_eq!(thread_spawns(), before + 2);
        std::fs::write(root.join(".git/index"), b"DIRC\0\0\0\x02\0\0\0\x01").unwrap();
        assert!(is_path_tracked(&sub, Path::new(NAME)).is_err());
    }

    #[test]
    fn sha256_and_case_variants() {
        for format in ["sha1", "sha256"] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            git(root, &["init", &format!("--object-format={format}")]);
            std::fs::create_dir(root.join(".lf")).unwrap();
            let name = if super::FOLD_CASE {
                ".lf/CONFIG.LOCAL.YAML"
            } else {
                NAME
            };
            std::fs::write(root.join(name), "agent: pi").unwrap();
            git(root, &["add", name]);
            assert!(is_path_tracked(root, Path::new(NAME)).unwrap());
        }
    }
}
