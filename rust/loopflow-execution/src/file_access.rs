//! File access belongs to the process macOS holds responsible for the agent.
//! Probe a new holder, since the caller may be a terminal with different grants.

pub use crate::observe::file_access as read;

#[cfg(not(target_os = "macos"))]
pub(crate) fn probe() -> Option<loopflow_model::contract::FileAccess> {
    None
}

#[cfg(target_os = "macos")]
pub(crate) use macos::probe;
#[cfg(target_os = "macos")]
pub use macos::probe_current_process;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use macos::responsible_pid;

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{CStr, CString};
    use std::fs::File;
    use std::io;
    use std::path::Path;

    use loopflow_model::contract::{FileAccess, FileAccessSubject, FullDiskAccess};

    use crate::installation::{account_home, is_retired_bundle};
    use crate::process::OsProcess;

    const SETTINGS: &str =
        "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles";

    unsafe extern "C" {
        fn lf_responsible_pid(pid: libc::pid_t) -> libc::pid_t;
        fn lf_bundle_display_name(
            path: *const libc::c_char,
            name: *mut libc::c_char,
            capacity: usize,
        ) -> bool;
    }

    pub(crate) fn probe() -> Option<FileAccess> {
        Some(
            crate::terminal_holder::client::probe_file_access()
                .unwrap_or_else(|_| reading(FileAccessSubject::Unknown, FullDiskAccess::Unknown)),
        )
    }

    pub(crate) fn responsible_pid(pid: u32) -> Option<u32> {
        // SAFETY: queries a pid by value and returns -1 if the SPI is absent.
        u32::try_from(unsafe { lf_responsible_pid(pid as libc::pid_t) }).ok()
    }

    /// Called only by the short-lived `lf holder file-access` process.
    pub fn probe_current_process() -> FileAccess {
        let subject = responsible_pid(std::process::id())
            .and_then(OsProcess::executable)
            .as_deref()
            .map(subject_for)
            .unwrap_or(FileAccessSubject::Unknown);
        let full_disk = match account_home() {
            Ok(home) => {
                // Open and immediately close. Never read any records or touch
                // the folders that would trigger per-folder consent.
                let db = home.join("Library/Application Support/com.apple.TCC/TCC.db");
                access_from_open(File::open(db).map(drop))
            }
            Err(_) => FullDiskAccess::Unknown,
        };
        reading(subject, full_disk)
    }

    fn access_from_open(result: io::Result<()>) -> FullDiskAccess {
        match result {
            Ok(()) => FullDiskAccess::Granted,
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                FullDiskAccess::NotGranted
            }
            Err(_) => FullDiskAccess::Unknown,
        }
    }

    fn subject_for(executable: &Path) -> FileAccessSubject {
        if let Some(bundle) = executable.ancestors().skip(1).find(|path| {
            path.extension().is_some_and(|ext| ext == "app") && !is_retired_bundle(path)
        }) {
            let name = display_name(bundle).unwrap_or_else(|| {
                bundle
                    .file_stem()
                    .expect("app bundle stem")
                    .to_string_lossy()
                    .into_owned()
            });
            FileAccessSubject::App {
                name,
                bundle_path: bundle.display().to_string(),
            }
        } else {
            FileAccessSubject::Binary {
                path: executable.display().to_string(),
            }
        }
    }

    fn display_name(bundle: &Path) -> Option<String> {
        let plist = bundle.join("Contents/Info.plist");
        let path = CString::new(plist.to_str()?).ok()?;
        let mut name = [0; 1024];
        // SAFETY: both buffers are live throughout the call. On success
        // Foundation wrote a NUL-terminated UTF-8 string within capacity.
        unsafe {
            lf_bundle_display_name(path.as_ptr(), name.as_mut_ptr(), name.len())
                .then(|| CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned())
        }
    }

    fn reading(subject: FileAccessSubject, full_disk: FullDiskAccess) -> FileAccess {
        let sentence = match &subject {
            FileAccessSubject::App { name, .. } => match full_disk {
                FullDiskAccess::Granted => format!("macOS lists agents as {name}. Full Disk Access is on."),
                FullDiskAccess::NotGranted => format!("macOS asks before agents open Desktop, Documents, or Downloads, and lists them as {name}. Full Disk Access is off."),
                _ => format!("macOS attributes agents to {name}, but Full Disk Access could not be verified."),
            },
            FileAccessSubject::Binary { path } => format!("Agents run as {path}. macOS lists this binary separately from Loopflow and does not prompt for folder access."),
            _ => "Could not determine which application macOS attributes agents to.".into(),
        };
        let app = matches!(subject, FileAccessSubject::App { .. });
        let warning = !app
            || !matches!(
                full_disk,
                FullDiskAccess::Granted | FullDiskAccess::NotGranted
            );
        FileAccess {
            subject,
            full_disk,
            sentence,
            warning,
            settings_url: app.then(|| SETTINGS.to_owned()),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_permission_denials_mean_full_disk_access_is_off() {
            assert_eq!(access_from_open(Ok(())), FullDiskAccess::Granted);
            for errno in [libc::EPERM, libc::EACCES] {
                assert_eq!(
                    access_from_open(Err(io::Error::from_raw_os_error(errno))),
                    FullDiskAccess::NotGranted
                );
            }
            assert_eq!(
                access_from_open(Err(io::ErrorKind::NotFound.into())),
                FullDiskAccess::Unknown
            );
        }

        #[test]
        fn nearest_bundle_uses_its_display_name_and_skips_retired_copies() {
            let root = tempfile::tempdir().unwrap();
            let bundle = root.path().join("Outer.app/Contents/Helpers/Loopflow.app");
            std::fs::create_dir_all(bundle.join("Contents")).unwrap();
            let path = bundle.join("Contents/MacOS/lf");
            assert!(
                matches!(subject_for(&path), FileAccessSubject::App { name, .. } if name == "Loopflow")
            );
            std::fs::write(bundle.join("Contents/Info.plist"),
                r#"<plist version="1.0"><dict><key>CFBundleDisplayName</key><string>Loopflow Dev</string></dict></plist>"#).unwrap();
            assert_eq!(
                subject_for(&path),
                FileAccessSubject::App {
                    name: "Loopflow Dev".into(),
                    bundle_path: bundle.display().to_string()
                }
            );
            let retired =
                Path::new("/Applications/.Loopflow.app.noindex/1/Loopflow.app/Contents/MacOS/lf");
            assert!(matches!(
                subject_for(retired),
                FileAccessSubject::Binary { .. }
            ));
        }

        #[test]
        fn only_app_readings_offer_system_settings() {
            let cases: Vec<FileAccess> = serde_json::from_str(include_str!(
                "../../../tests/fixtures/dto/contract_file_access.json"
            ))
            .unwrap();
            for expected in cases {
                assert_eq!(
                    reading(expected.subject.clone(), expected.full_disk),
                    expected
                );
            }
        }
    }
}
