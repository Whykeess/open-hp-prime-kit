use std::fs::OpenOptions;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

/// Safely escape a string for inclusion in AppleScript string literals (`"..."`).
///
/// Escapes `\` as `\\`, `"` as `\"`, and converts `\r\n`, `\r`, or `\n` to `\n`
/// so AppleScript cannot misinterpret or inject commands.
pub fn escape_applescript_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\\n");
            }
            '\n' => out.push_str("\\n"),
            _ => out.push(c),
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct Logger {
    pub log_file: PathBuf,
}

impl Logger {
    /// Create a new logger writing to stderr and appending to `log_file`.
    pub fn new(log_file: &Path) -> Self {
        if let Some(parent) = log_file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        Self {
            log_file: log_file.to_path_buf(),
        }
    }

    /// Log a message to stderr and append to `log_file`.
    pub fn log(&self, msg: &str) {
        let formatted = format!("[hp-prime-ck] {}\n", msg);
        eprint!("{}", formatted);
        self.append_log(&formatted);
    }

    /// Informational log entry.
    pub fn info(&self, msg: &str) {
        self.log(msg);
    }

    /// Error log entry. Writes to stderr, appends to `log_file`, and if running
    /// without a terminal (e.g. launched via macOS Finder), shows an AppleScript alert.
    pub fn error(&self, msg: &str) {
        let formatted = format!("[hp-prime-ck] ERROR: {}\n", msg);
        eprint!("{}", formatted);
        self.append_log(&formatted);

        if !std::io::stdin().is_terminal() {
            let escaped = escape_applescript_string(msg);
            let script = format!(
                "display alert \"HP Prime Connectivity Kit\" message \"{}\" as critical buttons {{\"OK\"}} default button \"OK\"",
                escaped
            );
            let _ = std::process::Command::new("osascript")
                .arg("-e")
                .arg(script)
                .status();
        }
    }

    /// Ask the user a yes/no question. Uses terminal stdin when interactive,
    /// or `osascript display dialog` when launched non-interactively.
    pub fn ask_yes_no(&self, prompt: &str) -> bool {
        if std::io::stdin().is_terminal() {
            eprint!("[hp-prime-ck] {} [y/N]: ", prompt);
            let _ = std::io::stderr().flush();

            let mut line = String::new();
            if std::io::stdin().read_line(&mut line).is_err() {
                return false;
            }
            let trimmed = line.trim();
            let ans = trimmed.eq_ignore_ascii_case("y") || trimmed.eq_ignore_ascii_case("yes");
            self.append_log(&format!(
                "[hp-prime-ck] Prompt: {} -> {}\n",
                prompt,
                if ans { "yes" } else { "no" }
            ));
            ans
        } else {
            let escaped = escape_applescript_string(prompt);
            let script = format!(
                "display dialog \"{}\" buttons {{\"No\", \"Yes\"}} default button \"No\" with title \"HP Prime Connectivity Kit\"",
                escaped
            );
            let ans = match std::process::Command::new("osascript")
                .arg("-e")
                .arg(script)
                .output()
            {
                Ok(output) => {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    output.status.success() && stdout.contains("button returned:Yes")
                }
                Err(_) => false,
            };
            self.append_log(&format!(
                "[hp-prime-ck] Prompt (GUI): {} -> {}\n",
                prompt,
                if ans { "yes" } else { "no" }
            ));
            ans
        }
    }

    fn append_log(&self, text: &str) {
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_file)
        {
            let _ = f.write_all(text.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_escape_applescript_string() {
        // Test backslash escape
        assert_eq!(
            escape_applescript_string("C:\\Program Files\\HP"),
            "C:\\\\Program Files\\\\HP"
        );
        // Test quote escape
        assert_eq!(
            escape_applescript_string(r#"Hello "World""#),
            r#"Hello \"World\""#
        );
        // Test newline and carriage return conversion
        assert_eq!(
            escape_applescript_string("line1\nline2\r\nline3\rline4"),
            "line1\\nline2\\nline3\\nline4"
        );
        // Test combination with special characters that could break AppleScript
        assert_eq!(
            escape_applescript_string("Quote: \" and Backslash: \\ and\nNew line"),
            "Quote: \\\" and Backslash: \\\\ and\\nNew line"
        );
    }

    #[test]
    fn test_logger_appends_to_file() {
        let dir = tempdir().unwrap();
        let log_path = dir.path().join("logs/hpck.log");
        let logger = Logger::new(&log_path);

        logger.info("Test info message");
        logger.log("Second log line");

        let content = std::fs::read_to_string(&log_path).unwrap();
        assert!(content.contains("[hp-prime-ck] Test info message\n"));
        assert!(content.contains("[hp-prime-ck] Second log line\n"));
    }
}
