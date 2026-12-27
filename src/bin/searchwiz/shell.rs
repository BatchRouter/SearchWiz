use std::io;
use std::path::Path;

/// Called on a worker thread: the system can take seconds.
pub(super) fn show(path: &Path, reveal: bool) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("The result has no absolute path.".into());
    }
    let shown = if reveal {
        wiz_base::reveal::file(path)
    } else {
        open(path)
    };
    shown.map_err(|error| {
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
fn open(path: &Path) -> io::Result<()> {
    wiz_base::windows_apps::open(path)
}

#[cfg(target_os = "macos")]
fn open(path: &Path) -> io::Result<()> {
    if std::process::Command::new("/usr/bin/open")
        .arg(path)
        .status()?
        .success()
    {
        Ok(())
    } else {
        Err(io::Error::other("Finder could not open this item."))
    }
}

#[cfg(target_os = "linux")]
fn open(path: &Path) -> io::Result<()> {
    use std::process::{Command, Stdio};

    launch(
        Command::new("xdg-open")
            .arg(path)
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
