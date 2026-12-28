//! A process fact snapshot shared by the feature modules.
//!
//! The OS enumeration itself lives in [`crate::platform`]; this module is
//! the platform-neutral shape (pid, executable name/path, thread count and
//! accumulated CPU time) plus the small pure helpers built on it.

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessInfo {
    pub pid: u32,
    /// Executable file name as reported by the OS (for example `cs2.exe`).
    pub exe_name: String,
    /// Full executable path when the OS let us read it.
    pub exe_path: Option<String>,
    pub thread_count: u32,
    /// Kernel + user time consumed so far, in seconds.
    pub cpu_time_secs: f64,
}

impl ProcessInfo {
    pub fn new(pid: u32, exe_name: impl Into<String>) -> Self {
        Self {
            pid,
            exe_name: exe_name.into(),
            exe_path: None,
            thread_count: 0,
            cpu_time_secs: 0.0,
        }
    }

    /// Lowercase executable file name (`C:\Games\CS2.EXE` becomes `cs2.exe`).
    pub fn normalized_name(&self) -> String {
        normalize_exe_name(&self.exe_name)
    }
}

/// Lowercase file name of an executable path or bare name.
pub fn normalize_exe_name(value: &str) -> String {
    let base = value
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(value)
        .trim()
        .trim_matches('"');
    base.to_lowercase()
}

/// CPU usage as a percentage of one core between two samples of the same
/// process. Non-positive elapsed time or a backwards-moving counter (pid
/// reuse) yields 0 rather than a fabricated value.
pub fn cpu_percent_between(previous_secs: f64, current_secs: f64, elapsed_secs: f64) -> f64 {
    if elapsed_secs <= 0.0 || !previous_secs.is_finite() || !current_secs.is_finite() {
        return 0.0;
    }
    let delta = current_secs - previous_secs;
    if delta < 0.0 {
        return 0.0;
    }
    delta / elapsed_secs * 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_name_normalization_takes_the_file_name_lowercase() {
        assert_eq!(normalize_exe_name(r"C:\Games\CS2.EXE"), "cs2.exe");
        assert_eq!(normalize_exe_name("Discord.exe"), "discord.exe");
        assert_eq!(
            normalize_exe_name(r"D:\Tools/TeamSpeak/ts3client.exe"),
            "ts3client.exe"
        );
    }

    #[test]
    fn cpu_percent_uses_elapsed_wall_time() {
        // 0.5s of CPU over 2s of wall time = 25% of one core.
        assert_eq!(cpu_percent_between(10.0, 10.5, 2.0), 25.0);
        assert_eq!(cpu_percent_between(10.0, 10.0, 2.0), 0.0);
        // Backwards counter (pid reuse) and zero elapsed never fabricate.
        assert_eq!(cpu_percent_between(10.0, 1.0, 2.0), 0.0);
        assert_eq!(cpu_percent_between(10.0, 20.0, 0.0), 0.0);
    }
}
