//! What happened and when, in `clarim.log`, for the day something goes wrong. Never what was said.
use std::io::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

const LARGEST: u64 = 1_000_000;
/// Before a line of an engine: the program that started it is the one that keeps the record.
pub const MARK: char = '\u{1}';
static ENGINE: AtomicBool = AtomicBool::new(false);
static QUIET: AtomicBool = AtomicBool::new(false);
static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// Only in the file: this terminal shows something else.
pub fn quiet() {
    QUIET.store(true, Ordering::Relaxed);
}

/// This process is an engine.
pub fn for_engine() {
    ENGINE.store(true, Ordering::Relaxed);
}

/// Where the program breaks is also kept. Not the message: it can have a piece of what was said.
pub fn breaks() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |about| {
        write(&format!("broke at {}", about.location().map_or_else(|| "?".into(), ToString::to_string)));
        before(about);
    }));
}

pub fn write(line: &str) {
    if ENGINE.load(Ordering::Relaxed) {
        eprintln!("{MARK}{}", line.replace('\n', " "));
        return;
    }
    if !QUIET.load(Ordering::Relaxed) {
        eprintln!("{line}");
    }
    // The tests run with the person's own folder.
    if cfg!(test) {
        return;
    }
    let mut file = FILE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if file.is_none() {
        let path = crate::agents::home().join("clarim.log");
        // One older file is kept.
        if std::fs::metadata(&path).is_ok_and(|about| about.len() > LARGEST) {
            let _ = std::fs::rename(&path, path.with_extension("old.log"));
        }
        *file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok();
    }
    if let Some(file) = file.as_mut() {
        let now = SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default();
        let _ = writeln!(file, "{}.{:03} {}", clock(now.as_secs()), now.subsec_millis(), line.replace('\n', " "));
    }
}

/// `2026-12-24 23:59:59`, in UTC. The day follows Howard Hinnant's `civil_from_days`.
fn clock(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400 + 719_468, seconds % 86_400);
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let shifted = (5 * day + 2) / 153;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year + era * 400 + u64::from(month <= 2);
    format!("{year}-{month:02}-{:02} {:02}:{:02}:{:02}", day - (153 * shifted + 2) / 5 + 1, rest / 3600, rest / 60 % 60, rest % 60)
}

#[cfg(test)]
mod tests {
    #[test]
    fn days_are_right() {
        assert_eq!(super::clock(0), "1970-01-01 00:00:00");
        assert_eq!(super::clock(1_709_251_199), "2024-02-29 23:59:59");
        assert_eq!(super::clock(1_798_156_800), "2026-12-25 00:00:00");
    }
}
