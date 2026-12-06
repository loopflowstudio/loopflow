//! Application acquisition of the retained Machine credential key.

use super::token_crypto::{parse_key, TokenCryptoError, KEY_BYTES};
use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::OsRng;
use base64::prelude::*;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

pub fn encryption_key() -> Result<[u8; KEY_BYTES], TokenCryptoError> {
    let override_path = env_key_path_override();
    #[cfg(target_os = "macos")]
    let allow_keychain = override_path.is_none() && !cfg!(test);
    let path = override_path.unwrap_or_else(default_key_path);
    load_or_create_retained_key(
        &path,
        || {
            if cfg!(test) {
                return Ok(false);
            }
            has_encrypted_tokens(&super::lf_home_dir().join("loopflow.db"))
        },
        || {
            #[cfg(target_os = "macos")]
            if allow_keychain && !super::custom_home_selected() {
                return load_key_from_macos_keychain();
            }
            Err(missing_key("restore the retained key file"))
        },
    )
}

fn load_or_create_retained_key(
    path: &Path,
    check_encrypted_tokens: impl FnOnce() -> Result<bool, TokenCryptoError>,
    recover_key: impl FnOnce() -> Result<[u8; KEY_BYTES], TokenCryptoError>,
) -> Result<[u8; KEY_BYTES], TokenCryptoError> {
    match std::fs::read_to_string(path) {
        Ok(value) => return parse_retained_key(&value),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    let key = if check_encrypted_tokens()? {
        recover_key()?
    } else {
        let mut key = [0u8; KEY_BYTES];
        OsRng.fill_bytes(&mut key);
        key
    };
    write_key_file(path, key)
}

fn parse_retained_key(value: &str) -> Result<[u8; KEY_BYTES], TokenCryptoError> {
    // A base64 decode error can quote a byte from its input.
    parse_key(value).map_err(|_| TokenCryptoError::InvalidKey("expected a 32-byte key".into()))
}

fn write_key_file(path: &Path, key: [u8; KEY_BYTES]) -> Result<[u8; KEY_BYTES], TokenCryptoError> {
    let encoded = BASE64_STANDARD_NO_PAD.encode(key);
    let parent = path
        .parent()
        .ok_or_else(|| TokenCryptoError::KeyRetrieval("key path has no parent".into()))?;
    std::fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(encoded.as_bytes())?;
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(path) {
        Ok(_) => Ok(key),
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
            parse_retained_key(&std::fs::read_to_string(path)?)
        }
        Err(error) => Err(error.error.into()),
    }
}

fn has_encrypted_tokens(path: &Path) -> Result<bool, TokenCryptoError> {
    if !path.try_exists()? {
        return Ok(false);
    }
    let inspect_error = |_| {
        TokenCryptoError::KeyRetrieval("could not inspect existing encrypted credentials".into())
    };
    let connection =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(inspect_error)?;
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM provider_tokens WHERE encrypted = 1)",
            [],
            |row| row.get(0),
        )
        .map_err(inspect_error)
}

fn missing_key(restore: &str) -> TokenCryptoError {
    TokenCryptoError::KeyRetrieval(format!(
        "existing encrypted credentials have no readable key; {restore}, or run `lf machine logout <provider>` for each unreadable stored login, then sign in again with `lf machine login <provider>`"
    ))
}

#[cfg(target_os = "macos")]
fn load_key_from_macos_keychain() -> Result<[u8; KEY_BYTES], TokenCryptoError> {
    let output = std::process::Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            "loopflow.provider-token-key",
            "-a",
            "default",
            "-w",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success());
    output
        .and_then(|output| parse_retained_key(&String::from_utf8_lossy(&output.stdout)).ok())
        .ok_or_else(|| {
            missing_key("restore the retained key file or unlock the macOS login Keychain once")
        })
}

#[cfg(test)]
fn default_key_path() -> PathBuf {
    std::env::temp_dir().join("loopflow-provider-token.key")
}

#[cfg(not(test))]
fn default_key_path() -> PathBuf {
    super::lf_home_dir().join("provider-token.key")
}

fn env_key_path_override() -> Option<PathBuf> {
    let path = std::env::var("LF_PROVIDER_TOKEN_KEY_PATH").ok()?;
    let trimmed = path.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::environment::EnvVarGuard;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn private_file_key_survives_reload_and_invalid_bytes_are_not_replaced() {
        let _lock = loopflow_test_support::env_lock()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("key");
        let _override = EnvVarGuard::set("LF_PROVIDER_TOKEN_KEY_PATH", path.to_str().unwrap());
        let key = encryption_key().unwrap();
        assert_eq!(
            load_or_create_retained_key(
                &path,
                || panic!("a retained key needs no database inspection"),
                || panic!("a retained key needs no recovery"),
            )
            .unwrap(),
            key
        );
        assert_private(&path);

        std::fs::write(&path, "unreadable-key").unwrap();
        assert!(encryption_key().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "unreadable-key");
    }

    #[test]
    fn a_file_only_store_does_not_replace_a_missing_key_for_encrypted_rows() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("provider-token.key");
        let database = directory.path().join("loopflow.db");
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch("CREATE TABLE provider_tokens (encrypted INTEGER NOT NULL)")
            .unwrap();
        let load = || {
            load_or_create_retained_key(
                &path,
                || has_encrypted_tokens(&database),
                || Err(missing_key("restore the retained key file")),
            )
        };

        connection
            .execute("INSERT INTO provider_tokens VALUES (1)", [])
            .unwrap();
        let error = load().unwrap_err().to_string();
        assert!(error.contains("restore the retained key file"), "{error}");
        assert!(error.contains("lf machine logout"), "{error}");
        assert!(!path.exists());

        connection
            .execute("DELETE FROM provider_tokens", [])
            .unwrap();
        assert!(load().is_ok());
        assert_private(&path);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn locked_keychain_blocks_only_existing_rows_and_an_unlocked_read_retains_the_key() {
        let _lock = loopflow_test_support::env_lock()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let directory = tempfile::tempdir().unwrap();
        let _path = EnvVarGuard::set("PATH", directory.path().to_str().unwrap());
        let security = directory.path().join("security");
        std::fs::write(&security, "#!/bin/sh\nexit 36\n").unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o700)).unwrap();

        let path = directory.path().join("provider-token.key");
        let load = |encrypted| {
            load_or_create_retained_key(&path, || Ok(encrypted), load_key_from_macos_keychain)
        };

        assert!(load(false).is_ok());
        assert_private(&path);
        std::fs::remove_file(&path).unwrap();
        for exit in [36, 44] {
            std::fs::write(&security, format!("#!/bin/sh\nexit {exit}\n")).unwrap();
            let error = load(true).unwrap_err().to_string();
            assert!(error.contains("unlock the macOS login Keychain"), "{error}");
            assert!(error.contains("lf machine logout"), "{error}");
            assert!(!path.exists());
        }

        let old_key = [42; KEY_BYTES];
        let unlocked = format!(
            "#!/bin/sh\nprintf '%s\\n' '{}'",
            BASE64_STANDARD_NO_PAD.encode(old_key)
        );
        std::fs::write(&security, &unlocked).unwrap();
        assert_eq!(load(true).unwrap(), old_key);
        assert_private(&path);

        std::fs::write(&security, "#!/bin/sh\nexit 36\n").unwrap();
        assert_eq!(load(true).unwrap(), old_key);

        // A still-running v0.16.1 process can remove the retained copy.
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&security, unlocked).unwrap();
        assert_eq!(load(true).unwrap(), old_key);
        assert_private(&path);
    }

    fn assert_private(path: &Path) {
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
