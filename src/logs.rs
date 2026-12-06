//! The debug log files in `w2r\logs\w2r-youtalk2much\`:
//! - one launch log per game launch, named by the launch time: `2026-12-06_00-01.log`;
//! - one match log per match: `match_2026-12-06_00-05-12.log`;
//! - past about 10 MB a file goes on in `..._2.log`, `..._3.log`; nothing is dropped;
//! - at each launch, launch logs outside both the last 50 launches and the last 14 days are
//!   deleted; match logs are never deleted except by the card's "Clean up match logs" button.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// About 10 MB per file.
pub const MAX_BYTES: u64 = 10 * 1024 * 1024;
pub const KEEP_LAUNCHES: usize = 50;
pub const KEEP_DAYS: u64 = 14;
pub const MATCH_PREFIX: &str = "match_";

/// A local date and time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

/// `2026-12-06_00-01`
pub fn launch_base(t: Stamp) -> String {
    format!("{:04}-{:02}-{:02}_{:02}-{:02}", t.year, t.month, t.day, t.hour, t.minute)
}

/// `match_2026-12-06_00-05-12`
pub fn match_base(t: Stamp) -> String {
    format!("{MATCH_PREFIX}{}-{:02}", launch_base(t), t.second)
}

/// Part 1 is `<base>.log`, then `<base>_2.log`, `<base>_3.log`...
pub fn part_name(base: &str, part: u32) -> String {
    if part <= 1 { format!("{base}.log") } else { format!("{base}_{part}.log") }
}

/// The launch a launch log belongs to (`2026-12-06_00-01` for `2026-12-06_00-01_2.log`), or
/// None for any other file (match logs included).
pub fn launch_of(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".log")?;
    let base = stem.get(..16)?;
    let rest = &stem[16..];
    let b = base.as_bytes();
    let shape = b.iter().enumerate().all(|(i, c)| match i {
        4 | 7 | 13 => *c == b'-',
        10 => *c == b'_',
        _ => c.is_ascii_digit(),
    });
    let part_ok = rest.is_empty()
        || (rest.len() > 1 && rest.starts_with('_') && rest[1..].bytes().all(|c| c.is_ascii_digit()));
    (shape && part_ok).then_some(base)
}

/// Which launch logs to delete, given every file in the folder with its age. A launch is kept
/// when it is one of the newest `KEEP_LAUNCHES` or younger than `KEEP_DAYS` (its newest file);
/// `current` is always kept. Only launch-log names are ever returned.
pub fn launch_logs_to_delete(files: &[(String, Duration)], current: &str) -> Vec<String> {
    let mut launches: Vec<(&str, Duration)> = Vec::new();
    for (name, age) in files {
        let Some(base) = launch_of(name) else { continue };
        match launches.iter_mut().find(|(b, _)| *b == base) {
            Some((_, a)) => *a = (*a).min(*age),
            None => launches.push((base, *age)),
        }
    }
    launches.sort_by(|a, b| b.0.cmp(a.0)); // newest first (the names sort by time)
    let max_age = Duration::from_secs(KEEP_DAYS * 24 * 3600);
    let doomed: Vec<&str> = launches
        .iter()
        .enumerate()
        .filter(|(i, (base, age))| *i >= KEEP_LAUNCHES && *age > max_age && *base != current)
        .map(|(_, (base, _))| *base)
        .collect();
    files
        .iter()
        .filter(|(name, _)| launch_of(name).is_some_and(|b| doomed.contains(&b)))
        .map(|(name, _)| name.clone())
        .collect()
}

/// Every file in `dir` with its age (by its last write).
pub fn list(dir: &Path) -> Vec<(String, Duration)> {
    let now = SystemTime::now();
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let age = e.metadata().ok()?.modified().ok().and_then(|m| now.duration_since(m).ok());
            Some((e.file_name().into_string().ok()?, age.unwrap_or_default()))
        })
        .collect()
}

/// Deletes the old launch logs in `dir`; returns how many files went.
pub fn prune_launch_logs(dir: &Path, current: &str) -> usize {
    launch_logs_to_delete(&list(dir), current)
        .iter()
        .filter(|name| fs::remove_file(dir.join(name)).is_ok())
        .count()
}

/// The match logs in `dir` (every part) and their total size, leaving out `open` (the match log
/// being written now).
pub fn match_logs(dir: &Path, open: Option<&Path>) -> (Vec<PathBuf>, u64) {
    let mut files = Vec::new();
    let mut bytes = 0;
    let Ok(entries) = fs::read_dir(dir) else { return (files, 0) };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        if !(name.starts_with(MATCH_PREFIX) && name.ends_with(".log")) {
            continue;
        }
        let path = e.path();
        if open.is_some_and(|o| o == path) {
            continue;
        }
        bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
        files.push(path);
    }
    (files, bytes)
}

/// A log file that goes on in a new part past `MAX_BYTES`.
pub struct Writer {
    dir: PathBuf,
    base: String,
    part: u32,
    file: File,
    bytes: u64,
}

impl Writer {
    /// Opens `<base>.log` in `dir` (made if missing) to append, or the first part that is not
    /// full yet.
    pub fn open(dir: &Path, base: &str) -> io::Result<Writer> {
        fs::create_dir_all(dir)?;
        let mut part = 1;
        loop {
            let path = dir.join(part_name(base, part));
            let len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if len < MAX_BYTES {
                let file = OpenOptions::new().create(true).append(true).open(&path)?;
                return Ok(Writer { dir: dir.to_path_buf(), base: base.to_string(), part, file, bytes: len });
            }
            part += 1;
        }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(part_name(&self.base, self.part))
    }

    pub fn write_line(&mut self, line: &str) -> io::Result<()> {
        let len = line.len() as u64;
        if self.bytes > 0 && self.bytes + len > MAX_BYTES {
            let next = Writer::open_part(&self.dir, &self.base, self.part + 1)?;
            *self = next;
        }
        self.file.write_all(line.as_bytes())?;
        self.bytes += len;
        Ok(())
    }

    fn open_part(dir: &Path, base: &str, part: u32) -> io::Result<Writer> {
        let path = dir.join(part_name(base, part));
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Writer { dir: dir.to_path_buf(), base: base.to_string(), part, file, bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Stamp = Stamp { year: 2026, month: 12, day: 6, hour: 0, minute: 1, second: 7 };
    const DAY: Duration = Duration::from_secs(24 * 3600);

    #[test]
    fn names() {
        assert_eq!(launch_base(T), "2026-12-06_00-01");
        assert_eq!(match_base(T), "match_2026-12-06_00-01-07");
        assert_eq!(part_name("2026-12-06_00-01", 1), "2026-12-06_00-01.log");
        assert_eq!(part_name("2026-12-06_00-01", 3), "2026-12-06_00-01_3.log");
    }

    #[test]
    fn launch_of_reads_launch_logs_only() {
        assert_eq!(launch_of("2026-12-06_00-01.log"), Some("2026-12-06_00-01"));
        assert_eq!(launch_of("2026-12-06_00-01_2.log"), Some("2026-12-06_00-01"));
        assert_eq!(launch_of("match_2026-12-06_00-01-07.log"), None);
        assert_eq!(launch_of("debug.log"), None);
        assert_eq!(launch_of("2026-12-06_00-01_x.log"), None);
        assert_eq!(launch_of("2026-12-06_00-01_.log"), None);
        assert_eq!(launch_of("2026-12-06_00-01.txt"), None);
        assert_eq!(launch_of("notes-2026-12-06.log"), None);
    }

    fn launch(i: usize) -> String {
        // distinct launches, newest = highest i
        format!("2026-{:02}-{:02}_10-00.log", 1 + i / 28, 1 + i % 28)
    }

    #[test]
    fn keeps_last_50_even_if_old() {
        let files: Vec<_> = (0..50).map(|i| (launch(i), 100 * DAY)).collect();
        assert!(launch_logs_to_delete(&files, "x").is_empty());
    }

    #[test]
    fn keeps_14_days_even_past_50() {
        let files: Vec<_> = (0..80).map(|i| (launch(i), 3 * DAY)).collect();
        assert!(launch_logs_to_delete(&files, "x").is_empty());
    }

    #[test]
    fn deletes_old_beyond_both() {
        let mut files: Vec<_> = (0..60).map(|i| (launch(i), 30 * DAY)).collect();
        files.push(("match_2025-01-01_00-00-00.log".into(), 400 * DAY));
        files.push(("notes.log".into(), 400 * DAY));
        let gone = launch_logs_to_delete(&files, "x");
        assert_eq!(gone.len(), 10);
        // the ten oldest launches go
        for i in 0..10 {
            assert!(gone.contains(&launch(i)));
        }
        assert!(!gone.iter().any(|n| n.starts_with(MATCH_PREFIX) || n == "notes.log"));
    }

    #[test]
    fn parts_go_with_their_launch_and_current_stays() {
        let mut files: Vec<_> = (0..51).map(|i| (launch(i), 30 * DAY)).collect();
        let oldest = launch_of(&launch(0)).unwrap().to_string();
        files.push((format!("{oldest}_2.log"), 30 * DAY));
        let gone = launch_logs_to_delete(&files, "x");
        assert_eq!(gone.len(), 2);
        assert!(launch_logs_to_delete(&files, &oldest).is_empty());
    }

    #[test]
    fn writer_rolls_to_a_new_part() {
        let dir = std::env::temp_dir().join(format!("yt2m-logs-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut w = Writer::open(&dir, "2026-12-06_00-01").unwrap();
        let line = "x".repeat(1024 * 1024);
        for _ in 0..12 {
            w.write_line(&line).unwrap();
        }
        assert!(w.path().ends_with("2026-12-06_00-01_2.log"));
        let first = fs::metadata(dir.join("2026-12-06_00-01.log")).unwrap().len();
        let second = fs::metadata(dir.join("2026-12-06_00-01_2.log")).unwrap().len();
        assert_eq!(first, MAX_BYTES);
        assert_eq!(first + second, 12 * 1024 * 1024);
        // a reopen appends to the part that is not full
        drop(w);
        let w = Writer::open(&dir, "2026-12-06_00-01").unwrap();
        assert!(w.path().ends_with("2026-12-06_00-01_2.log"));
        drop(w);
        let _ = fs::remove_dir_all(&dir);
    }
}
