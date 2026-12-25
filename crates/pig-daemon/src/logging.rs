//! Daily-rolling file logging for `pig-daemon`.
//!
//! Routes `target = "pig_api"` events (emitted when `PIG_LOG_API=1/true/on/yes`)
//! to `{data_dir}/logs/pig-api.log.YYYY-MM-DD`, and general daemon/core logs to
//! `{data_dir}/logs/pig-daemon.log.YYYY-MM-DD` (with `pig_api` excluded from the
//! main log). Zero external subscriber crates required.

use std::fmt::{self, Write as _};
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

/// Install the global daemon file logger under `{data_dir}/logs`.
/// Safe to call once at startup; silently ignores a pre-installed subscriber
/// (for example in integration tests).
pub fn init(data_dir: &Path) {
    let log_dir = data_dir.join("logs");
    if fs::create_dir_all(&log_dir).is_err() {
        return;
    }
    let max_level = parse_rust_log_level().unwrap_or(Level::INFO);
    let subscriber = DaemonLogSubscriber::new(log_dir, max_level);
    let _ = tracing::subscriber::set_global_default(subscriber);
}

fn parse_rust_log_level() -> Option<Level> {
    let raw = std::env::var("RUST_LOG").ok()?;
    let token = raw.trim().to_ascii_lowercase();
    if token.contains("trace") {
        Some(Level::TRACE)
    } else if token.contains("debug") {
        Some(Level::DEBUG)
    } else if token.contains("info") {
        Some(Level::INFO)
    } else if token.contains("warn") {
        Some(Level::WARN)
    } else if token.contains("error") {
        Some(Level::ERROR)
    } else {
        None
    }
}

struct DailyWriter {
    dir: PathBuf,
    prefix: &'static str,
    current_day: String,
    file: Option<File>,
}

impl DailyWriter {
    fn new(dir: PathBuf, prefix: &'static str) -> Self {
        Self {
            dir,
            prefix,
            current_day: String::new(),
            file: None,
        }
    }

    fn write_line(&mut self, day: &str, line: &str) {
        if self.current_day != day || self.file.is_none() {
            let _ = fs::create_dir_all(&self.dir);
            let path = self.dir.join(format!("{}.{day}", self.prefix));
            self.file = OpenOptions::new().create(true).append(true).open(path).ok();
            self.current_day.clear();
            self.current_day.push_str(day);
        }
        if let Some(file) = self.file.as_mut() {
            let _ = file.write_all(line.as_bytes());
            let _ = file.write_all(b"\n");
            let _ = file.flush();
        }
    }
}

struct DaemonLogSubscriber {
    max_level: Level,
    next_span_id: AtomicU64,
    main_writer: Mutex<DailyWriter>,
    api_writer: Mutex<DailyWriter>,
}

impl DaemonLogSubscriber {
    fn new(log_dir: PathBuf, max_level: Level) -> Self {
        Self {
            max_level,
            next_span_id: AtomicU64::new(1),
            main_writer: Mutex::new(DailyWriter::new(log_dir.clone(), "pig-daemon.log")),
            api_writer: Mutex::new(DailyWriter::new(log_dir, "pig-api.log")),
        }
    }
}

impl Subscriber for DaemonLogSubscriber {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        if metadata.target() == "pig_api" {
            return true;
        }
        *metadata.level() <= self.max_level
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        let id = self.next_span_id.fetch_add(1, Ordering::Relaxed).max(1);
        Id::from_u64(id)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let metadata = event.metadata();
        if !self.enabled(metadata) {
            return;
        }
        let mut visitor = FieldFormatter::default();
        event.record(&mut visitor);
        let (day, timestamp) = utc_day_and_timestamp();
        let target = metadata.target();
        if target == "pig_api" {
            let line = format!("{timestamp} {}", visitor.finish());
            if let Ok(mut writer) = self.api_writer.lock() {
                writer.write_line(&day, &line);
            }
            return;
        }
        let level = metadata.level();
        let line = format!("{timestamp} {level:>5} {target}: {}", visitor.finish());
        if let Ok(mut writer) = self.main_writer.lock() {
            writer.write_line(&day, &line);
        }
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

#[derive(Default)]
struct FieldFormatter {
    message: Option<String>,
    extras: String,
}

impl FieldFormatter {
    fn finish(self) -> String {
        match (self.message, self.extras.is_empty()) {
            (Some(msg), true) => msg,
            (Some(msg), false) => format!("{msg} {}", self.extras),
            (None, _) => self.extras,
        }
    }

    fn push_extra(&mut self, name: &str, value: fmt::Arguments<'_>) {
        if !self.extras.is_empty() {
            self.extras.push(' ');
        }
        let _ = write!(&mut self.extras, "{name}={value}");
    }
}

impl Visit for FieldFormatter {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = Some(value.to_string());
        } else {
            self.push_extra(field.name(), format_args!("{value:?}"));
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.message = Some(format!("{value:?}"));
        } else {
            self.push_extra(field.name(), format_args!("{value:?}"));
        }
    }
}

fn utc_day_and_timestamp() -> (String, String) {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let total_secs = duration.as_secs();
    let millis = duration.subsec_millis();
    let days = (total_secs / 86_400) as i64;
    let secs_of_day = total_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    let day_str = format!("{year:04}-{month:02}-{day:02}");
    let ts_str = format!("{day_str}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z");
    (day_str, ts_str)
}

/// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01 UTC).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_date_matches_known_epochs() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
    }

    #[test]
    fn routes_pig_api_and_main_logs_to_separate_daily_files() {
        let dir = std::env::temp_dir().join(format!(
            "pig-daemon-log-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let subscriber = DaemonLogSubscriber::new(dir.clone(), Level::INFO);
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "pig_api", "==> test api request");
            tracing::warn!(target: "pig_daemon::test", code = 42, "general warning");
        });

        let (day, _) = utc_day_and_timestamp();
        let api_log = fs::read_to_string(dir.join(format!("pig-api.log.{day}"))).unwrap();
        let main_log = fs::read_to_string(dir.join(format!("pig-daemon.log.{day}"))).unwrap();

        assert!(api_log.contains("==> test api request"), "{api_log}");
        assert!(!api_log.contains("general warning"), "{api_log}");
        assert!(main_log.contains("general warning"), "{main_log}");
        assert!(main_log.contains("code=42"), "{main_log}");
        assert!(!main_log.contains("==> test api request"), "{main_log}");

        let _ = fs::remove_dir_all(&dir);
    }
}
