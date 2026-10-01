//! Operating-system protection for verified received files, before publication.
//! This code saves and marks a file; it never executes one.

use hub_core::ids::AccountId;
use std::{collections::VecDeque, path::PathBuf, sync::Mutex};
use std::{io, path::Path};

static SAVED_ATTACHMENTS: Mutex<VecDeque<(AccountId, PathBuf)>> = Mutex::new(VecDeque::new());

pub(crate) fn record_saved_attachment(
    account: AccountId,
    destination: &Path,
) -> Result<(), crate::state::DesktopStateError> {
    let mut saved = SAVED_ATTACHMENTS
        .lock()
        .map_err(|_| crate::state::DesktopStateError::StateUnavailable)?;
    saved.retain(|(owner, path)| *owner != account || path != destination);
    saved.push_back((account, destination.to_path_buf()));
    while saved.len() > 128 {
        saved.pop_front();
    }
    Ok(())
}

pub(crate) fn saved_attachment_path(
    account: AccountId,
    destination: &str,
) -> Result<PathBuf, crate::state::DesktopStateError> {
    let saved = SAVED_ATTACHMENTS
        .lock()
        .map_err(|_| crate::state::DesktopStateError::StateUnavailable)?;
    let path = Path::new(destination);
    saved
        .iter()
        .find(|(owner, held)| *owner == account && held == path)
        .map(|(_, held)| held.clone())
        .ok_or(crate::state::DesktopStateError::SpaceAttachmentSourceUnavailable)
}

/// A stable origin for Hub's peer-to-peer attachments. No contact identity,
/// message id, content hash or fabricated web address is disclosed to the OS.
const RECEIVED_SOURCE: &str = "hub://received-attachment";

pub(crate) fn protect_received_file(staging: &Path, destination: &Path) -> io::Result<()> {
    protect_platform(staging, destination)
}

pub(crate) fn export_protection_hook() -> (
    hub_app::AttachmentExportProtection,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    export_protection_hook_with(protect_received_file)
}

fn export_protection_hook_with(
    protect: impl FnOnce(&Path, &Path) -> io::Result<()> + Send + 'static,
) -> (
    hub_app::AttachmentExportProtection,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let failed = Arc::new(AtomicBool::new(false));
    let from_hook = Arc::clone(&failed);
    let hook = Box::new(move |staging: &Path, destination: &Path| {
        let result = protect(staging, destination);
        if result.is_err() {
            from_hook.store(true, Ordering::Release);
        }
        result
    });
    (hook, failed)
}

pub(crate) fn export_error(
    protection_failed: &std::sync::atomic::AtomicBool,
    ordinary_error: crate::state::DesktopStateError,
) -> crate::state::DesktopStateError {
    if protection_failed.load(std::sync::atomic::Ordering::Acquire) {
        crate::state::DesktopStateError::AttachmentProtectionFailed
    } else {
        ordinary_error
    }
}

#[cfg(target_os = "windows")]
fn protect_platform(staging: &Path, destination: &Path) -> io::Result<()> {
    // Attachment Services is apartment-threaded. A Tokio blocking worker can
    // already be MTA and cannot switch apartments; never reuse that context.
    std::thread::scope(|scope| {
        scope
            .spawn(move || protect_windows_in_sta(staging, destination))
            .join()
            .map_err(|_| io::Error::other("attachment protection thread failed"))?
    })
}

#[cfg(target_os = "windows")]
fn protect_windows_in_sta(staging: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            Foundation::HMODULE,
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            System::LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
                GetModuleHandleExW,
            },
            UI::Shell::{AttachmentServices, IAttachmentExecute},
        },
        core::{GUID, Interface, PCWSTR},
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // Balanced only for a successful initialization on this thread.
            unsafe { CoUninitialize() };
        }
    }
    let wide = |value: &std::ffi::OsStr| -> io::Result<Vec<u16>> {
        let mut value: Vec<u16> = value.encode_wide().collect();
        if value.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid file path",
            ));
        }
        value.push(0);
        Ok(value)
    };
    let local = wide(staging.as_os_str())?;
    let name = wide(destination.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "missing received file name")
    })?)?;
    let source = wide(std::ffi::OsStr::new(RECEIVED_SOURCE))?;
    let title = wide(std::ffi::OsStr::new("Hub"))?;
    let mut zone_path = staging.as_os_str().to_os_string();
    zone_path.push(":Zone.Identifier");
    let zone = format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={RECEIVED_SOURCE}\r\n");
    // Submit an explicitly internet-marked staging file even though Hub's
    // custom origin scheme may have no configured URL-zone mapping.
    std::fs::write(&zone_path, &zone)?;
    let os_error = |error: windows::core::Error| io::Error::other(error.to_string());
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .map_err(os_error)?;
    let _apartment = Apartment;
    // Each NUL-terminated buffer outlives its synchronous COM calls. Save runs
    // registered attachment policy/antivirus; Execute is deliberately never called.
    unsafe {
        let attachment: IAttachmentExecute =
            CoCreateInstance(&AttachmentServices, None, CLSCTX_INPROC_SERVER).map_err(os_error)?;
        // Shell work may outlive this STA. Pin the actual server code before
        // releasing it; FROM_ADDRESS treats this pointer as code, not a string.
        let server_method = Interface::vtable(&attachment).Save;
        let mut module = HMODULE::default();
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            PCWSTR(server_method as *const () as *const u16),
            &mut module,
        )
        .map_err(os_error)?;
        attachment
            .SetClientGuid(&GUID::from_u128(0x30f0b240_a6e0_41ef_99fb_c8a4fc2f2f69))
            .map_err(os_error)?;
        attachment
            .SetClientTitle(PCWSTR(title.as_ptr()))
            .map_err(os_error)?;
        attachment
            .SetLocalPath(PCWSTR(local.as_ptr()))
            .map_err(os_error)?;
        attachment
            .SetFileName(PCWSTR(name.as_ptr()))
            .map_err(os_error)?;
        attachment
            .SetSource(PCWSTR(source.as_ptr()))
            .map_err(os_error)?;
        attachment.Save().map_err(os_error)?;
    }
    // An unfamiliar peer-to-peer scheme must never weaken the internet zone.
    // Save above still performs the registered policy/scan. Stamp a conservative
    // zone after it succeeds, including when Windows chooses not to persist one.
    std::fs::write(zone_path, zone)
}

#[cfg(target_os = "macos")]
fn protect_platform(staging: &Path, _destination: &Path) -> io::Result<()> {
    use std::{
        ffi::CString,
        os::unix::ffi::OsStrExt,
        time::{SystemTime, UNIX_EPOCH},
    };
    let path = CString::new(staging.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid file path"))?;
    let name = c"com.apple.quarantine";
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    let quarantine = format!("0083;{seconds:x};Hub;");
    // The path and attribute buffers remain alive for this synchronous call.
    // No follow-up open/execute is issued; Gatekeeper handles a later user open.
    let result = unsafe {
        libc::setxattr(
            path.as_ptr(),
            name.as_ptr(),
            quarantine.as_ptr().cast(),
            quarantine.len(),
            0,
            0,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn protect_platform(_staging: &Path, _destination: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn protected_files_keep_their_mark_when_the_process_outlives_the_sta_calls() {
        let directory = tempfile::tempdir().unwrap();
        let mut saved = Vec::new();
        for index in 0..2 {
            let staged = directory.path().join(format!(".delayed-{index}.tmp"));
            let destination = directory.path().join(format!("received-{index}.txt"));
            let contents = format!("received attachment lifetime fixture {index}\n");
            std::fs::write(&staged, contents.as_bytes()).unwrap();
            protect_received_file(&staged, &destination).unwrap();
            std::fs::rename(&staged, &destination).unwrap();
            saved.push((destination, contents));
        }
        // Keep this process alive after both short STA apartments tear down.
        // A delayed shell callback must not jump into an unloaded module.
        std::thread::sleep(std::time::Duration::from_secs(10));
        for (destination, contents) in saved {
            assert_eq!(std::fs::read(&destination).unwrap(), contents.as_bytes());
            let zone =
                std::fs::read_to_string(format!("{}:Zone.Identifier", destination.display()))
                    .unwrap();
            assert!(zone.contains("ZoneId=3"));
            assert!(zone.contains(RECEIVED_SOURCE));
        }
    }

    #[test]
    fn submitted_to_attachment_services_and_has_internet_zone_before_publication() {
        // Independent worker apartment: no COM initialization from the runner.
        std::thread::spawn(|| {
            let directory = tempfile::tempdir().unwrap();
            let staged = directory.path().join(".received.tmp");
            let destination = directory.path().join("received.txt");
            std::fs::write(&staged, b"received attachment test\n").unwrap();
            protect_received_file(&staged, &destination).unwrap();
            std::fs::rename(&staged, &destination).unwrap();
            let zone =
                std::fs::read_to_string(format!("{}:Zone.Identifier", destination.display()))
                    .unwrap();
            assert!(zone.contains("ZoneId=3"));
            assert!(zone.contains(RECEIVED_SOURCE));
            assert_eq!(
                std::fs::read(&destination).unwrap(),
                b"received attachment test\n"
            );
        })
        .join()
        .unwrap();
    }

    #[test]
    fn received_file_protection_uses_sta_even_from_existing_mta_worker() {
        std::thread::spawn(|| {
            use windows::Win32::System::Com::{
                COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
            };
            struct Mta;
            impl Drop for Mta {
                fn drop(&mut self) {
                    unsafe { CoUninitialize() };
                }
            }
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
                .ok()
                .unwrap();
            let _mta = Mta;
            let directory = tempfile::tempdir().unwrap();
            let staged = directory.path().join(".mta-received.tmp");
            let destination = directory.path().join("from-mta.txt");
            std::fs::write(&staged, b"received from an MTA worker").unwrap();
            protect_received_file(&staged, &destination).unwrap();
            std::fs::rename(&staged, &destination).unwrap();
            assert!(
                std::fs::read_to_string(format!("{}:Zone.Identifier", destination.display()))
                    .unwrap()
                    .contains("ZoneId=3")
            );
        })
        .join()
        .unwrap();
    }
}

#[cfg(test)]
mod saved_path_tests {
    use super::*;

    #[test]
    fn reveal_requires_a_recorded_save_in_the_same_account() {
        let owner = AccountId::from_bytes([0x3a; 32]);
        let other = AccountId::from_bytes([0x3b; 32]);
        let directory = tempfile::tempdir().unwrap();
        let saved = directory.path().join("received.exe");
        let arbitrary = directory.path().join("arbitrary.exe");
        record_saved_attachment(owner, &saved).unwrap();
        assert_eq!(
            saved_attachment_path(owner, &saved.to_string_lossy()).unwrap(),
            saved
        );
        assert!(saved_attachment_path(other, &saved.to_string_lossy()).is_err());
        assert!(saved_attachment_path(owner, &arbitrary.to_string_lossy()).is_err());
        // There is no executable-open branch: the only admitted action is a
        // reveal of the recorded destination, with the extension preserved.
        assert_eq!(saved.extension().unwrap(), "exe");
    }

    #[test]
    fn only_a_failed_os_protection_hook_has_the_protection_failure_ipc_code() {
        use crate::{commands::CommandError, state::DesktopStateError};
        let directory = tempfile::tempdir().unwrap();
        let staged = directory.path().join(".received.tmp");
        let destination = directory.path().join("received.txt");
        std::fs::write(&staged, b"verified staging").unwrap();
        for fail in [false, true] {
            let (hook, failure) = export_protection_hook_with(move |staged, intended| {
                assert_eq!(std::fs::read(staged).unwrap(), b"verified staging");
                assert_eq!(intended.file_name().unwrap(), "received.txt");
                if fail {
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "injected OS protection refusal",
                    ))
                } else {
                    Ok(())
                }
            });
            assert!(matches!(
                export_error(
                    &failure,
                    DesktopStateError::SpaceAttachmentSourceUnavailable
                ),
                DesktopStateError::SpaceAttachmentSourceUnavailable
            ));
            assert_eq!(hook(&staged, &destination).is_err(), fail);
            let error = export_error(
                &failure,
                DesktopStateError::SpaceAttachmentSourceUnavailable,
            );
            if fail {
                assert!(matches!(
                    error,
                    DesktopStateError::AttachmentProtectionFailed
                ));
            } else {
                assert!(matches!(
                    error,
                    DesktopStateError::SpaceAttachmentSourceUnavailable
                ));
            }
            let json = serde_json::to_value(CommandError::from(error)).unwrap();
            assert_eq!(
                json["code"],
                if fail {
                    "attachment_protection_failed"
                } else {
                    "space_attachment_source_unavailable"
                }
            );
            assert!(!destination.exists());
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod quarantine_tests {
    use super::*;
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    #[test]
    fn received_file_keeps_quarantine_and_contents_after_publication() {
        let directory = tempfile::tempdir().unwrap();
        let staged = directory.path().join(".received.tmp");
        let destination = directory.path().join("received.txt");
        let contents = b"received attachment quarantine test\n";
        std::fs::write(&staged, contents).unwrap();
        protect_received_file(&staged, &destination).unwrap();
        std::fs::rename(&staged, &destination).unwrap();
        let path = CString::new(destination.as_os_str().as_bytes()).unwrap();
        let mut value = [0_u8; 256];
        // The destination and output buffers outlive the synchronous read.
        let length = unsafe {
            libc::getxattr(
                path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        assert!(length > 0, "{}", io::Error::last_os_error());
        let length = usize::try_from(length).unwrap();
        assert!(length <= value.len());
        let attribute = std::str::from_utf8(&value[..length]).unwrap();
        let fields: Vec<_> = attribute.split(';').collect();
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[0], "0083");
        assert!(u64::from_str_radix(fields[1], 16).is_ok());
        assert_eq!(fields[2], "Hub");
        assert_eq!(std::fs::read(destination).unwrap(), contents);
    }
}
