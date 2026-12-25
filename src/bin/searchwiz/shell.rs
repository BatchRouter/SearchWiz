use std::io;
use std::path::Path;

pub(super) fn show(path: &Path, reveal: bool) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("The result has no absolute path.".into());
    }
    show_native(path, reveal).map_err(|error| {
        let action = if reveal { "reveal" } else { "open" };
        format!("Could not {action} this result. {error}")
    })
}

#[cfg(windows)]
pub(super) fn set_app_identity() {
    use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
    use windows_sys::w;

    // The UTF-16 literal is NUL terminated and remains live for the call.
    unsafe { SetCurrentProcessExplicitAppUserModelID(w!("io.github.linkek.findwiz")) };
}

#[cfg(not(windows))]
pub(super) fn set_app_identity() {}

#[cfg(windows)]
fn show_native(path: &Path, reveal: bool) -> io::Result<()> {
    native::show(path, reveal)
}

#[cfg(windows)]
mod native {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Path, PathBuf, Prefix};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::ERROR_CANCELLED;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_IDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
        SHOpenFolderAndSelectItems, SHParseDisplayName, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    pub(super) fn show(path: &Path, reveal: bool) -> io::Result<()> {
        // This worker owns the COM apartment.
        let initialized = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        if initialized < 0 {
            return Err(io::Error::from_raw_os_error(initialized));
        }
        let result = ShellItem::new(path).and_then(|item| {
            if reveal {
                let status = unsafe { SHOpenFolderAndSelectItems(item.0, 0, null(), 0) };
                if status < 0 {
                    return Err(io::Error::from_raw_os_error(status));
                }
                Ok(())
            } else {
                open_item(&item)
            }
        });
        unsafe { CoUninitialize() };
        result
    }

    /// One shell item, named exactly. Given a path, Windows Shell can prefer a
    /// program, so opening `Report` could run `Report.exe` beside it. An ID list
    /// names only an item that exists.
    struct ShellItem(*mut ITEMIDLIST);

    impl ShellItem {
        /// COM must be initialized.
        fn new(path: &Path) -> io::Result<Self> {
            let path: Vec<u16> = shell_path(path)
                .as_os_str()
                .encode_wide()
                .chain([0])
                .collect();
            let mut item = null_mut();
            let status =
                unsafe { SHParseDisplayName(path.as_ptr(), null_mut(), &mut item, 0, null_mut()) };
            let item = Self(item);
            if status < 0 || item.0.is_null() {
                return Err(io::Error::from_raw_os_error(status));
            }
            Ok(item)
        }
    }

    impl Drop for ShellItem {
        fn drop(&mut self) {
            unsafe { CoTaskMemFree(self.0.cast()) };
        }
    }

    /// The shell parser does not take `/`, `..` or the `\\?\` prefix.
    fn shell_path(path: &Path) -> PathBuf {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let mut parts = path.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return path;
        };
        let mut plain = std::ffi::OsString::new();
        match prefix.kind() {
            Prefix::VerbatimDisk(drive) => plain.push(format!("{}:", char::from(drive))),
            Prefix::VerbatimUNC(server, share) => {
                plain.push(r"\\");
                plain.push(server);
                plain.push(r"\");
                plain.push(share);
            }
            _ => return path,
        }
        plain.push(parts.as_path());
        plain.into()
    }

    /// COM must be initialized.
    fn open_item(item: &ShellItem) -> io::Result<()> {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // The calling thread can end right after this, and the app shows errors itself.
            fMask: SEE_MASK_IDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: windows_sys::w!("open"),
            nShow: SW_SHOWNORMAL,
            lpIDList: item.0.cast(),
            ..Default::default()
        };
        if unsafe { ShellExecuteExW(&mut info) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        // The user chose Cancel in a Windows prompt.
        if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            Ok(())
        } else {
            Err(error)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs;
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::UI::Shell::SHGetPathFromIDListW;

        fn item_path(path: &Path) -> std::ffi::OsString {
            let item = ShellItem::new(path).unwrap();
            let mut buffer = [0; 260];
            assert_ne!(
                unsafe { SHGetPathFromIDListW(item.0, buffer.as_mut_ptr()) },
                0
            );
            let length = buffer.iter().position(|&unit| unit == 0).unwrap();
            std::ffi::OsString::from_wide(&buffer[..length])
        }

        #[test]
        fn shell_items_name_the_exact_file_or_folder() {
            let fixture = tempfile::tempdir().unwrap();
            // The temporary folder can have a short name, which the shell expands.
            let root = fs::canonicalize(fixture.path()).unwrap();
            fs::create_dir(root.join("Report")).unwrap();
            for name in ["Report.exe", "README", "README.exe", "Gone.exe"] {
                fs::write(root.join(name), b"fixture").unwrap();
            }
            unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
            let items = ["Report", "Report.exe", "README", "README.exe"].map(|name| {
                let path = root.join(name);
                (item_path(&path), shell_path(&path))
            });
            let missing = ShellItem::new(&root.join("Gone")).is_err();
            unsafe { CoUninitialize() };
            for (item, path) in items {
                assert_eq!(item, path.as_os_str());
            }
            assert!(missing);
        }

        #[test]
        fn shell_paths_are_plain_windows_paths() {
            for (path, plain) in [
                (r"C:\Files\README", r"C:\Files\README"),
                ("C:/Files/./Old/../README", r"C:\Files\README"),
                (r"\\?\C:\Files\README", r"C:\Files\README"),
                (r"\\?\C:\", r"C:\"),
                (r"\\server\share\README", r"\\server\share\README"),
                (r"\\?\UNC\server\share\README", r"\\server\share\README"),
            ] {
                assert_eq!(shell_path(Path::new(path)).as_os_str(), plain);
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn show_native(path: &Path, reveal: bool) -> io::Result<()> {
    use std::process::Command;

    let mut command = Command::new("/usr/bin/open");
    if reveal {
        command.arg("-R");
    }
    if command.arg(path).status()?.success() {
        Ok(())
    } else {
        Err(io::Error::other("Finder could not show this item."))
    }
}

#[cfg(target_os = "linux")]
fn show_native(path: &Path, reveal: bool) -> io::Result<()> {
    use std::process::{Command, Stdio};

    if reveal
        && Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--timeout",
                "3",
                "--dest",
                "org.freedesktop.FileManager1",
                "--object-path",
                "/org/freedesktop/FileManager1",
                "--method",
                "org.freedesktop.FileManager1.ShowItems",
            ])
            .arg(format!("['{}']", file_uri(path)))
            .arg("''")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    {
        return Ok(());
    }
    let target = if reveal {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    launch(
        Command::new("xdg-open")
            .arg(target)
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
        std::time::Duration::from_secs(2),
    )
}

/// `xdg-open` can run the application itself and return only when it closes.
/// Report a failure that comes early and otherwise take the item as opened.
#[cfg(target_os = "linux")]
fn launch(command: &mut std::process::Command, wait: std::time::Duration) -> io::Result<()> {
    let mut child = command.spawn()?;
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(child.wait());
    });
    if let Ok(status) = receive.recv_timeout(wait)
        && !status?.success()
    {
        return Err(io::Error::other(
            "The desktop could not open this location.",
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn file_uri(path: &Path) -> String {
    use std::fmt::Write as _;
    use std::os::unix::ffi::OsStrExt;

    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").expect("writing to a String");
        }
    }
    uri
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::launch;
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn a_handler_that_stays_open_does_not_hold_the_action() {
        let started = Instant::now();
        launch(Command::new("sleep").arg("1"), Duration::from_millis(20)).unwrap();
        assert!(started.elapsed() < Duration::from_millis(900));
        assert!(launch(&mut Command::new("false"), Duration::from_secs(1)).is_err());
    }
}
