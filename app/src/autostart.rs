//! Start at login: a systemd user unit with a restart loop, with the XDG
//! autostart entry as the fallback when there is no systemd user manager.
//!
//! If the app ever dies, the microphones would stay open; the unit restarts it
//! within a second and the app mutes on startup. The unit is tied to the
//! graphical session and passes the session environment through.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config;

/// Unit name in the user manager.
pub const UNIT_NAME: &str = "holdmic.service";

/// Written when "start at login" is on and systemd is not available.
pub const AUTOSTART_CONTENT: &str = "\
[Desktop Entry]
Type=Application
Name=HoldMic
Comment=Push-to-talk for your microphone
Exec=holdmic --background
Icon=uk.stov.HoldMic
Terminal=false
Categories=AudioVideo;Audio;Utility;
X-GNOME-Autostart-enabled=true
";

/// Graphical session variables the app needs.
const SESSION_ENVIRONMENT: &str = "WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP \
XDG_SESSION_TYPE XDG_SESSION_ID HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK";

/// `$XDG_CONFIG_HOME/systemd/user`.
pub fn unit_dir() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir).join("systemd").join("user"),
        _ => home().join(".config").join("systemd").join("user"),
    }
}

pub fn unit_path() -> PathBuf {
    unit_dir().join(UNIT_NAME)
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The unit file. `exec` is the binary that is running right now.
pub fn unit_file(exec: &str) -> String {
    format!(
        "\
[Unit]
Description=HoldMic push-to-talk
PartOf=graphical-session.target
After=graphical-session.target

[Service]
Type=simple
ExecStart=\"{exec}\" --background
Restart=on-failure
RestartSec=1
Environment=XDG_RUNTIME_DIR=%t
PassEnvironment={SESSION_ENVIRONMENT}

[Install]
WantedBy=graphical-session.target
"
    )
}

/// Apply the "start at login" setting. Returns a problem description, if any.
pub fn apply(enabled: bool) -> Option<String> {
    if enabled {
        match install_systemd() {
            Ok(()) => {
                // The unit replaced the old autostart entry.
                let _ = std::fs::remove_file(config::autostart_path());
                None
            }
            Err(systemd_problem) => match write_desktop() {
                Ok(()) => None,
                Err(err) => Some(format!(
                    "{systemd_problem}; the autostart entry failed too: {err}"
                )),
            },
        }
    } else {
        let mut problems = Vec::new();
        if systemd_available() {
            if let Err(err) = remove_systemd() {
                problems.push(err);
            }
        }
        if let Err(err) = remove_desktop() {
            problems.push(format!("cannot remove the autostart entry: {err}"));
        }
        problems.into_iter().next()
    }
}

fn install_systemd() -> Result<(), String> {
    if !systemd_available() {
        return Err("no systemd user manager".to_string());
    }
    let exec = std::env::current_exe()
        .map_err(|err| format!("cannot find the HoldMic binary: {err}"))?;
    let content = unit_file(&exec.display().to_string());
    let changed = write_if_changed(&unit_path(), &content)
        .map_err(|err| format!("cannot write {}: {err}", unit_path().display()))?;
    if changed {
        run_systemctl(&["daemon-reload"])?;
    }
    if !is_enabled() {
        run_systemctl(&["enable", UNIT_NAME])?;
    }
    Ok(())
}

fn remove_systemd() -> Result<(), String> {
    if unit_path().exists() {
        let _ = run_systemctl(&["disable", UNIT_NAME]);
        std::fs::remove_file(unit_path())
            .map_err(|err| format!("cannot remove {}: {err}", unit_path().display()))?;
        let _ = run_systemctl(&["daemon-reload"]);
    }
    Ok(())
}

/// A user manager socket is what makes `systemctl --user` work.
fn systemd_available() -> bool {
    config::runtime_dir().join("systemd").join("private").exists()
}

fn is_enabled() -> bool {
    Command::new("systemctl")
        .arg("--user")
        .args(["is-enabled", UNIT_NAME])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn run_systemctl(args: &[&str]) -> Result<(), String> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|err| format!("cannot run systemctl: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(format!(
            "systemctl --user {} failed{}",
            args.join(" "),
            if message.is_empty() {
                String::new()
            } else {
                format!(": {message}")
            }
        ))
    }
}

fn write_desktop() -> io::Result<()> {
    write_if_changed(&config::autostart_path(), AUTOSTART_CONTENT).map(|_| ())
}

fn remove_desktop() -> io::Result<()> {
    match std::fs::remove_file(config::autostart_path()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Write only when the content differs; returns whether it wrote.
fn write_if_changed(path: &Path, content: &str) -> io::Result<bool> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        if existing == content {
            return Ok(false);
        }
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "holdmic".to_string());
    let tmp = path.with_file_name(format!("{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, content)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_restarts_and_follows_the_session() {
        let unit = unit_file("/usr/local/bin/holdmic");
        assert!(unit.contains("ExecStart=\"/usr/local/bin/holdmic\" --background"));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("RestartSec=1"));
        assert!(unit.contains("PartOf=graphical-session.target"));
        assert!(unit.contains("After=graphical-session.target"));
        assert!(unit.contains("WantedBy=graphical-session.target"));
        assert!(unit.contains("PassEnvironment="));
        assert!(unit.contains("WAYLAND_DISPLAY"));
        assert!(unit.contains("Environment=XDG_RUNTIME_DIR=%t"));
    }

    #[test]
    fn desktop_entry_has_what_is_needed() {
        assert!(AUTOSTART_CONTENT.starts_with("[Desktop Entry]"));
        assert!(AUTOSTART_CONTENT.contains("Exec=holdmic --background"));
        assert!(AUTOSTART_CONTENT.contains("Icon=uk.stov.HoldMic"));
        assert!(AUTOSTART_CONTENT.contains("Type=Application"));
    }

    #[test]
    fn writes_then_removes() {
        let dir = std::env::temp_dir().join(format!("holdmic-autostart-{}", std::process::id()));
        let path = dir.join("uk.stov.HoldMic.desktop");
        assert!(write_if_changed(&path, AUTOSTART_CONTENT).expect("write"));
        assert!(!write_if_changed(&path, AUTOSTART_CONTENT).expect("no rewrite"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), AUTOSTART_CONTENT);
        std::fs::remove_file(&path).expect("remove");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unit_paths_live_under_the_config_home() {
        let path = unit_path();
        assert_eq!(path.file_name().unwrap(), UNIT_NAME);
        assert!(path.to_string_lossy().contains("systemd"));
    }
}
