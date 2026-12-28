//! Start-with-Windows registration (ticket 02).
//!
//! The application runs elevated, so autostart is a scheduled task that runs
//! with highest privileges at logon. A plain Run key would start the app
//! without elevation or trigger a prompt on every boot.
//!
//! The decision logic is pure and tested here. The Windows apply step calls
//! `schtasks.exe` and is only compiled for Windows.

use anyhow::{Result, bail};
use std::path::Path;

/// Name of the scheduled task created for autostart.
pub const TASK_NAME: &str = "TITAN Control";

/// What the sync step should do with the scheduled task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Create or overwrite the task so it points at the current executable.
    Register { command: String },
    /// Delete the task that exists but is no longer wanted.
    Remove,
    /// Nothing to change.
    Nothing,
}

/// Quoted command line stored in the task, so paths with spaces work.
pub fn task_command(exe_path: &Path) -> String {
    format!("\"{}\"", exe_path.display())
}

/// Decide the action. `enabled` is the persisted setting, `task_exists` is
/// whether the scheduled task is currently present.
///
/// An enabled setting always re-registers, so a moved executable is corrected
/// on the next start.
pub fn decide(enabled: bool, task_exists: bool, command: &str) -> Action {
    if enabled {
        Action::Register {
            command: command.to_owned(),
        }
    } else if task_exists {
        Action::Remove
    } else {
        Action::Nothing
    }
}

/// Apply the persisted setting to the scheduled task. Returns the action taken.
///
/// Windows only: uses `schtasks.exe`, without a console window. Other targets
/// do nothing, so tests and cross-checks stay quiet.
#[cfg(windows)]
pub fn sync(enabled: bool) -> Result<Action> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let schtasks = |args: &[&str]| -> Result<std::process::Output> {
        Ok(Command::new("schtasks")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()?)
    };

    let exe = std::env::current_exe()?;
    let command = task_command(&exe);
    let exists = schtasks(&["/query", "/tn", TASK_NAME])?.status.success();
    let action = decide(enabled, exists, &command);

    match &action {
        Action::Register { command } => {
            let out = schtasks(&[
                "/create",
                "/f",
                "/sc",
                "onlogon",
                "/rl",
                "highest",
                "/tn",
                TASK_NAME,
                "/tr",
                command,
            ])?;
            if !out.status.success() {
                bail!("schtasks /create failed with status {}", out.status);
            }
        }
        Action::Remove => {
            let out = schtasks(&["/delete", "/f", "/tn", TASK_NAME])?;
            if !out.status.success() {
                bail!("schtasks /delete failed with status {}", out.status);
            }
        }
        Action::Nothing => {}
    }
    Ok(action)
}

/// Non-Windows targets have no scheduled tasks to manage.
#[cfg(not(windows))]
pub fn sync(_enabled: bool) -> Result<Action> {
    Ok(Action::Nothing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn task_command_quotes_a_path_with_spaces() {
        let exe = PathBuf::from(r"C:\Program Files\TITAN Control\titan-desktop.exe");
        assert_eq!(
            task_command(&exe),
            r#""C:\Program Files\TITAN Control\titan-desktop.exe""#
        );
    }

    #[test]
    fn task_command_quotes_a_path_without_spaces() {
        let exe = PathBuf::from(r"D:\apps\titan-desktop.exe");
        assert_eq!(task_command(&exe), r#""D:\apps\titan-desktop.exe""#);
    }

    #[test]
    fn enabled_registers_even_when_the_task_already_exists() {
        // Re-registering keeps the stored executable path up to date.
        assert_eq!(
            decide(true, true, r#""D:\new\titan-desktop.exe""#),
            Action::Register {
                command: r#""D:\new\titan-desktop.exe""#.to_owned()
            }
        );
    }

    #[test]
    fn enabled_registers_when_the_task_is_missing() {
        assert_eq!(
            decide(true, false, r#""D:\a.exe""#),
            Action::Register {
                command: r#""D:\a.exe""#.to_owned()
            }
        );
    }

    #[test]
    fn disabled_removes_an_existing_task() {
        assert_eq!(decide(false, true, r#""D:\a.exe""#), Action::Remove);
    }

    #[test]
    fn disabled_without_a_task_changes_nothing() {
        assert_eq!(decide(false, false, r#""D:\a.exe""#), Action::Nothing);
    }

    #[test]
    fn manifest_requests_administrator_for_the_whole_app() {
        let manifest = include_str!("../app.manifest");
        assert!(
            manifest.contains("requireAdministrator"),
            "app.manifest must request administrator rights"
        );
    }
}
