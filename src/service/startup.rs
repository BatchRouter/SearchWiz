//! Opt-in desktop-session registration for the current user.

use std::io;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;

// Keep the login registration identity across upgrades.
const ID: &str = "io.github.linkek.findwiz";
const BACKGROUND: &str = "--background";

pub fn login_state() -> io::Result<bool> {
    platform::registered()
}

pub fn set_login_startup(enabled: bool, executable: &Path) -> io::Result<()> {
    if super::has_state_dir_override() {
        return Err(io::Error::other(
            "Sign-in startup can only be changed when using the default state directory.",
        ));
    }
    if enabled && (!executable.is_absolute() || !executable.is_file()) {
        return Err(io::Error::other(
            "Could not locate the SearchWiz desktop executable.",
        ));
    }
    #[cfg(target_os = "linux")]
    let executable = &installed_path(
        executable,
        super::absolute_env("APPDIR"),
        super::absolute_env("APPIMAGE"),
    );
    platform::configure(enabled, executable)
}

/// An AppImage runs from a temporary directory, so register the file the user keeps.
/// Both variables also reach apps started from another AppImage, which must keep their own path.
#[cfg(target_os = "linux")]
fn installed_path(
    executable: &Path,
    appdir: Option<PathBuf>,
    appimage: Option<PathBuf>,
) -> PathBuf {
    match (appdir, appimage) {
        (Some(appdir), Some(appimage)) if executable.starts_with(&appdir) && appimage.is_file() => {
            appimage
        }
        _ => executable.to_path_buf(),
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn login_startup_uses_the_appimage_only_for_its_own_executable() {
    let directory = tempfile::tempdir().unwrap();
    let image = directory.path().join("SearchWiz.AppImage");
    std::fs::write(&image, "").unwrap();
    let mount = Some(PathBuf::from("/tmp/.mount_Search"));
    let mounted = Path::new("/tmp/.mount_Search/usr/bin/searchwiz");
    let installed = Path::new("/usr/bin/searchwiz");
    let path = |executable, image: Option<&PathBuf>| {
        installed_path(executable, mount.clone(), image.cloned())
    };
    assert_eq!(path(mounted, Some(&image)), image);
    assert_eq!(path(installed, Some(&image)), installed);
    assert_eq!(path(mounted, None), mounted);
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStrExt;
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE},
    };

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    pub fn registered() -> io::Result<bool> {
        let current = RegKey::predef(HKEY_CURRENT_USER);
        match current.open_subkey_with_flags(KEY, KEY_QUERY_VALUE) {
            Ok(key) => match key.get_raw_value(ID) {
                Ok(_) => Ok(true),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(error) => Err(error),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub fn configure(enabled: bool, executable: &Path) -> io::Result<()> {
        let current = RegKey::predef(HKEY_CURRENT_USER);
        if enabled {
            let command = command(executable)?;
            let (key, _) = current.create_subkey(KEY)?;
            key.set_value(ID, &command)
        } else {
            let result = current
                .open_subkey_with_flags(KEY, KEY_SET_VALUE)
                .and_then(|key| key.delete_value(ID));
            match result {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            }
        }
    }

    fn command(executable: &Path) -> io::Result<OsString> {
        let mut command = OsString::from("\"");
        command.push(executable);
        command.push("\" ");
        command.push(BACKGROUND);
        if command.encode_wide().count() > 260 {
            return Err(io::Error::other(
                "The SearchWiz executable path is too long for Windows sign-in startup.",
            ));
        }
        Ok(command)
    }

    #[cfg(test)]
    #[test]
    fn registry_command_keeps_unicode_and_spaces_within_the_executable_argument() {
        assert_eq!(
            command(Path::new(r"C:\Test Files\Ångström\searchwiz.exe")).unwrap(),
            r#""C:\Test Files\Ångström\searchwiz.exe" --background"#
        );
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    pub fn registered() -> io::Result<bool> {
        match fs::symlink_metadata(path()?) {
            Ok(metadata) => Ok(metadata.is_file()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub fn configure(enabled: bool, executable: &Path) -> io::Result<()> {
        let path = path()?;
        if !enabled {
            return match fs::remove_file(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            };
        }
        let text = executable
            .to_str()
            .filter(|text| !text.chars().any(char::is_control))
            .ok_or_else(|| {
                io::Error::other(
                    "The SearchWiz executable path cannot be stored for login startup.",
                )
            })?;
        let content = registration(text);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        super::super::write_atomic(&path, content.as_bytes())
    }

    #[cfg(target_os = "macos")]
    fn path() -> io::Result<PathBuf> {
        Ok(super::super::home_dir()?.join(format!("Library/LaunchAgents/{ID}.plist")))
    }

    #[cfg(not(target_os = "macos"))]
    fn path() -> io::Result<PathBuf> {
        let config = match super::super::absolute_env("XDG_CONFIG_HOME") {
            Some(dir) => dir,
            None => super::super::home_dir()?.join(".config"),
        };
        Ok(config.join(format!("autostart/{ID}.desktop")))
    }

    #[cfg(target_os = "macos")]
    fn registration(executable: &str) -> String {
        let escaped = executable
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{ID}</string>
    <key>ProgramArguments</key>
    <array><string>{escaped}</string><string>{BACKGROUND}</string></array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#
        )
    }

    #[cfg(not(target_os = "macos"))]
    fn registration(executable: &str) -> String {
        // Keep the command fixed for launchers that validate it before
        // expanding %% in the arguments. The fixed script receives the
        // executable path and flag as positional arguments.
        let command = desktop_argument(r#"exec "$@""#);
        let executable = desktop_argument(executable);
        format!(
            "[Desktop Entry]\nType=Application\nName=SearchWiz background index\nExec=/bin/sh -c {command} searchwiz {executable} {BACKGROUND}\nTerminal=false\n"
        )
    }

    #[cfg(not(target_os = "macos"))]
    fn desktop_argument(argument: &str) -> String {
        let mut quoted = String::new();
        for character in argument.chars() {
            match character {
                '"' | '`' | '$' | '\\' => {
                    quoted.push('\\');
                    quoted.push(character);
                }
                '%' => quoted.push_str("%%"),
                other => quoted.push(other),
            }
        }
        let escaped = quoted.replace('\\', "\\\\");
        format!("\"{escaped}\"")
    }

    #[cfg(all(test, not(target_os = "macos")))]
    #[test]
    fn desktop_entry_quotes_before_field_code_expansion() {
        let desktop = registration("/home/Å Name/Files=$100%/searchwiz");
        assert!(desktop.contains("Exec=/bin/sh -c "));
        assert!(
            desktop.contains(r#" searchwiz "/home/Å Name/Files=\\$100%%/searchwiz" --background"#)
        );
        assert_eq!(desktop_argument(r#"exec "$@""#), r#""exec \\"\\$@\\"""#);
    }

    #[cfg(all(test, target_os = "macos"))]
    #[test]
    fn launch_agent_xml_preserves_argument_boundaries() {
        let plist = registration("/Applications/A & B <x>.app/Contents/MacOS/searchwiz");
        assert!(plist.contains("<string>/Applications/A &amp; B &lt;x&gt;.app/Contents/MacOS/searchwiz</string><string>--background</string>"));
    }
}
