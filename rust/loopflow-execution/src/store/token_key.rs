//! Application acquisition of the retained Machine credential key.

use super::token_crypto::{parse_key, TokenCryptoError, KEY_BYTES};
use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::OsRng;
use base64::prelude::*;
use once_cell::sync::OnceCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const KEYCHAIN_SERVICE: &str = "loopflow.provider-token-key";
const KEYCHAIN_ACCOUNT: &str = "default";
static CACHED_KEY: OnceCell<[u8; KEY_BYTES]> = OnceCell::new();

pub fn encryption_key() -> Result<[u8; KEY_BYTES], TokenCryptoError> {
    CACHED_KEY.get_or_try_init(load_or_create_key).copied()
}

fn load_or_create_key() -> Result<[u8; KEY_BYTES], TokenCryptoError> {
    let path = fallback_key_path();
    // An explicit file (or test store) is isolated; never inspect the OS keyring.
    if cfg!(test) || env_key_path_override().is_some() {
        return load_or_create_file_key(&path);
    }
    #[cfg(target_os = "macos")]
    {
        load_or_create_macos_key(&path, has_encrypted_tokens)
    }
    #[cfg(not(target_os = "macos"))]
    {
        load_or_create_non_macos_key(&path, has_encrypted_tokens)
    }
}

fn load_or_create_file_key(path: &Path) -> Result<[u8; KEY_BYTES], TokenCryptoError> {
    if let Some(value) = load_key_from_path(path)? {
        return parse_key(&value);
    }
    let key = generate_key();
    write_key_file(path, key)
}

#[cfg(target_os = "macos")]
fn load_or_create_macos_key(
    legacy_path: &Path,
    check_encrypted_tokens: impl FnOnce() -> Result<bool, TokenCryptoError>,
) -> Result<[u8; KEY_BYTES], TokenCryptoError> {
    if let Some(value) = load_key_from_macos_keychain()? {
        let key = parse_key(&value)?;
        // Remove a redundant legacy plaintext key file once Keychain holds the same key.
        if let Ok(Some(legacy)) = load_key_from_path(legacy_path) {
            if parse_key(&legacy).ok() == Some(key) {
                let _ = std::fs::remove_file(legacy_path);
            }
        }
        return Ok(key);
    }

    if let Some(legacy) = load_key_from_path(legacy_path)? {
        let key = parse_key(&legacy)?;
        let stored = store_or_load_macos_keychain_key(key)?;
        if stored == key {
            let _ = std::fs::remove_file(legacy_path);
        }
        return Ok(stored);
    }

    if check_encrypted_tokens()? {
        return Err(TokenCryptoError::KeyRetrieval(
            "existing encrypted credentials have no readable key; unlock the login Keychain or set LF_PROVIDER_TOKEN_KEY_PATH".into(),
        ));
    }

    let key = generate_key();
    store_or_load_macos_keychain_key(key)
}

#[cfg(not(target_os = "macos"))]
fn load_or_create_non_macos_key(
    path: &Path,
    check_encrypted_tokens: impl FnOnce() -> Result<bool, TokenCryptoError>,
) -> Result<[u8; KEY_BYTES], TokenCryptoError> {
    if let Some(value) = load_key_from_path(path)? {
        return parse_key(&value);
    }
    let retained = match load_key_from_platform() {
        Ok(key) => key,
        Err(_) if !check_encrypted_tokens()? => None,
        Err(error) => return Err(error),
    };
    let key = match retained {
        Some(value) => parse_key(&value)?,
        None => {
            if check_encrypted_tokens()? {
                return Err(TokenCryptoError::KeyRetrieval(
                    "existing encrypted credentials have no readable key; restore the retained key file or unlock the original keyring".into(),
                ));
            }
            generate_key()
        }
    };
    write_key_file(path, key)
}

fn generate_key() -> [u8; KEY_BYTES] {
    let mut key = [0u8; KEY_BYTES];
    OsRng.fill_bytes(&mut key);
    key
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
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            parse_key(&std::fs::read_to_string(path)?)
        }
        Err(error) => Err(TokenCryptoError::Io(error.error)),
    }
}

fn has_encrypted_tokens() -> Result<bool, TokenCryptoError> {
    let path = crate::store::lf_home_dir().join("loopflow.db");
    if !path.exists() {
        return Ok(false);
    }
    let connection =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| {
                TokenCryptoError::KeyRetrieval(
                    "could not inspect existing encrypted credentials".into(),
                )
            })?;
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM provider_tokens WHERE encrypted = 1)",
            [],
            |row| row.get(0),
        )
        .map_err(|_| {
            TokenCryptoError::KeyRetrieval(
                "could not inspect existing encrypted credentials".into(),
            )
        })
}

#[cfg(not(target_os = "macos"))]
fn load_key_from_platform() -> Result<Option<String>, TokenCryptoError> {
    #[cfg(target_os = "linux")]
    {
        load_key_from_secret_tool()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(None)
    }
}

#[cfg(target_os = "macos")]
fn load_key_from_macos_keychain() -> Result<Option<String>, TokenCryptoError> {
    let output = Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            KEYCHAIN_ACCOUNT,
            "-w",
        ])
        .output()
        .map_err(TokenCryptoError::Io)?;
    if !output.status.success() {
        // errSecItemNotFound (-25300) is security(1)'s exit 44. Locked,
        // denied or unavailable Keychain is unknown, never an absent key.
        if output.status.code() == Some(44) {
            return Ok(None);
        }
        return Err(TokenCryptoError::KeyRetrieval(
            "macOS Keychain unavailable; unlock the login Keychain, or set LF_PROVIDER_TOKEN_KEY_PATH for headless machines".into(),
        ));
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() {
        Err(TokenCryptoError::InvalidKey("stored key is empty".into()))
    } else {
        Ok(Some(value))
    }
}

#[cfg(target_os = "macos")]
fn store_or_load_macos_keychain_key(
    key: [u8; KEY_BYTES],
) -> Result<[u8; KEY_BYTES], TokenCryptoError> {
    let encoded = BASE64_STANDARD_NO_PAD.encode(key);
    // Pipe the command over stdin (`security -i`) so the key never appears in process argv.
    let mut child = Command::new("security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(TokenCryptoError::Io)?;
    if let Some(mut stdin) = child.stdin.take() {
        writeln!(
            stdin,
            "add-generic-password -s {KEYCHAIN_SERVICE} -a {KEYCHAIN_ACCOUNT} -T /usr/bin/security -w {encoded}"
        )
        .map_err(TokenCryptoError::Io)?;
    }
    let _ = child.wait().map_err(TokenCryptoError::Io)?;
    // Read back from Keychain both to verify persistence before removing any
    // legacy file and to adopt the winning key on a concurrent first-run race.
    if let Some(stored) = load_key_from_macos_keychain()? {
        return parse_key(&stored);
    }
    Err(TokenCryptoError::KeyRetrieval(
        "could not store token key in macOS Keychain; unlock the login Keychain, or set LF_PROVIDER_TOKEN_KEY_PATH for headless machines".into(),
    ))
}

#[cfg(target_os = "linux")]
fn load_key_from_secret_tool() -> Result<Option<String>, TokenCryptoError> {
    if !command_available("secret-tool") {
        return Ok(None);
    }
    let output = Command::new("secret-tool")
        .args([
            "lookup",
            "service",
            KEYCHAIN_SERVICE,
            "account",
            KEYCHAIN_ACCOUNT,
        ])
        .output()
        .map_err(TokenCryptoError::Io)?;
    if !output.status.success() {
        return Ok(None);
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() {
        Err(TokenCryptoError::InvalidKey("stored key is empty".into()))
    } else {
        Ok(Some(value))
    }
}

#[cfg(target_os = "linux")]
fn command_available(command: &str) -> bool {
    Command::new(command)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

fn load_key_from_path(path: &Path) -> Result<Option<String>, TokenCryptoError> {
    if !path.exists() {
        return Ok(None);
    }
    let value = std::fs::read_to_string(path)?.trim().to_string();
    if value.is_empty() {
        Err(TokenCryptoError::InvalidKey("stored key is empty".into()))
    } else {
        Ok(Some(value))
    }
}

#[cfg(test)]
fn fallback_key_path() -> PathBuf {
    env_key_path_override()
        .unwrap_or_else(|| std::env::temp_dir().join("loopflow-provider-token.key"))
}

#[cfg(not(test))]
fn fallback_key_path() -> PathBuf {
    env_key_path_override()
        .unwrap_or_else(|| crate::store::lf_home_dir().join("provider-token.key"))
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
    use super::load_or_create_key;

    #[test]
    fn private_file_key_survives_reload_and_invalid_bytes_are_not_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let _lock = loopflow_test_support::env_lock()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("key");
        let previous = std::env::var_os("LF_PROVIDER_TOKEN_KEY_PATH");
        std::env::set_var("LF_PROVIDER_TOKEN_KEY_PATH", &path);
        let key = load_or_create_key().unwrap();
        assert_eq!(load_or_create_key().unwrap(), key);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::write(&path, "unreadable-key").unwrap();
        assert!(load_or_create_key().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "unreadable-key");
        match previous {
            Some(value) => std::env::set_var("LF_PROVIDER_TOKEN_KEY_PATH", value),
            None => std::env::remove_var("LF_PROVIDER_TOKEN_KEY_PATH"),
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn locked_keychain_is_unknown_and_only_item_not_found_is_absence() {
        use std::os::unix::fs::PermissionsExt;
        let _lock = loopflow_test_support::env_lock()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let directory = tempfile::tempdir().unwrap();
        let security = directory.path().join("security");
        let previous = std::env::var_os("PATH");
        std::env::set_var("PATH", directory.path());
        std::fs::write(&security, "#!/bin/sh\nexit 36\n").unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(super::load_key_from_macos_keychain().is_err());
        std::fs::write(&security, "#!/bin/sh\nexit 44\n").unwrap();
        assert_eq!(super::load_key_from_macos_keychain().unwrap(), None);
        match previous {
            Some(value) => std::env::set_var("PATH", value),
            None => std::env::remove_var("PATH"),
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_stores_key_in_keychain_only_and_migrates_legacy_file() {
        use base64::prelude::*;
        use std::os::unix::fs::PermissionsExt;

        let _lock = loopflow_test_support::env_lock()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let directory = tempfile::tempdir().unwrap();
        let store_file = directory.path().join("mock-keychain-value");
        let security = directory.path().join("security");
        let script = format!(
            "#!/bin/sh\n\
             STORE=\"{store}\"\n\
             if [ \"$1\" = \"find-generic-password\" ]; then\n\
               if [ -f \"$STORE\" ]; then\n\
                 cat \"$STORE\"\n\
                 exit 0\n\
               fi\n\
               exit 44\n\
             elif [ \"$1\" = \"-i\" ]; then\n\
               if [ ! -f \"$STORE\" ]; then\n\
                 awk '{{for (i=1; i<=NF; i++) if ($i == \"-w\" && i < NF) {{ printf \"%s\", $(i+1); exit }}}}' > \"$STORE\"\n\
               else\n\
                 cat >/dev/null\n\
               fi\n\
               exit 0\n\
             fi\n\
             exit 1\n",
            store = store_file.display()
        );
        std::fs::write(&security, script).unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o700)).unwrap();

        let previous_path = std::env::var_os("PATH");
        std::env::set_var(
            "PATH",
            format!("{}:/bin:/usr/bin", directory.path().display()),
        );

        // Fresh macOS install: key goes into Keychain and no plaintext file is created.
        let legacy_path = directory.path().join("provider-token.key");
        let created = super::load_or_create_macos_key(&legacy_path, || Ok(false)).unwrap();
        assert!(!legacy_path.exists());
        assert!(store_file.exists());
        assert_eq!(
            super::load_or_create_macos_key(&legacy_path, || Ok(true)).unwrap(),
            created
        );

        // Redundant legacy file matching Keychain is cleaned up automatically.
        std::fs::write(&legacy_path, BASE64_STANDARD_NO_PAD.encode(created)).unwrap();
        assert_eq!(
            super::load_or_create_macos_key(&legacy_path, || Ok(true)).unwrap(),
            created
        );
        assert!(!legacy_path.exists());

        // Legacy plaintext file with empty Keychain migrates into Keychain and is removed.
        std::fs::remove_file(&store_file).unwrap();
        let legacy_key = [42u8; super::KEY_BYTES];
        std::fs::write(&legacy_path, BASE64_STANDARD_NO_PAD.encode(legacy_key)).unwrap();
        assert_eq!(
            super::load_or_create_macos_key(&legacy_path, || Ok(true)).unwrap(),
            legacy_key
        );
        assert!(!legacy_path.exists());
        assert_eq!(
            std::fs::read_to_string(&store_file).unwrap(),
            BASE64_STANDARD_NO_PAD.encode(legacy_key)
        );

        // Empty Keychain + no legacy file + existing encrypted tokens fails closed.
        std::fs::remove_file(&store_file).unwrap();
        assert!(super::load_or_create_macos_key(&legacy_path, || Ok(true)).is_err());
        assert!(!legacy_path.exists());

        match previous_path {
            Some(value) => std::env::set_var("PATH", value),
            None => std::env::remove_var("PATH"),
        }
    }
}
