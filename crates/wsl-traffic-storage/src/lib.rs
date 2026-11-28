//! History and settings storage boundary.

#![deny(missing_docs)]

pub mod error;

pub use error::StorageError;

use directories::ProjectDirs;
use redb::{Database, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Logical storage schema version reserved for future migrations.
pub const STORAGE_SCHEMA_VERSION: u16 = 0;

/// Minimum allowed polling interval in milliseconds.
pub const MIN_POLL_INTERVAL_MS: u64 = 250;
/// Maximum allowed polling interval in milliseconds.
pub const MAX_POLL_INTERVAL_MS: u64 = 60_000;
/// Minimum allowed overlay opacity percentage.
pub const MIN_OVERLAY_OPACITY: u8 = 50;
/// Maximum allowed overlay opacity percentage.
pub const MAX_OVERLAY_OPACITY: u8 = 100;

pub use wsl_traffic_core::SpeedUnit;

/// User configuration settings for WSL Traffic Monitor.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct UserSettings {
    /// Polling interval in milliseconds (default: 1000, clamped to 250..=60000).
    pub poll_interval_ms: u64,
    /// Speed display units (default: `SpeedUnit::Bytes`).
    pub speed_unit: SpeedUnit,
    /// Whether the application runs at Windows startup (default: false).
    pub run_at_startup: bool,
    /// Whether the floating overlay is visible (default: true).
    #[serde(default = "default_true")]
    pub show_overlay: bool,
    /// Saved X position of the floating overlay (`None` for auto/bottom-right).
    #[serde(default)]
    pub overlay_x: Option<i32>,
    /// Saved Y position of the floating overlay (`None` for auto/bottom-right).
    #[serde(default)]
    pub overlay_y: Option<i32>,
    /// Whether overlay position is locked from dragging (default: false).
    #[serde(default)]
    pub overlay_locked: bool,
    /// Overlay opacity percentage (50-100, default: 90).
    #[serde(default = "default_opacity")]
    pub overlay_opacity: u8,
    /// Whether the first-run system tray welcome notification has already been shown.
    #[serde(default)]
    pub has_shown_welcome: bool,
}

fn default_true() -> bool {
    true
}

fn default_opacity() -> u8 {
    90
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            poll_interval_ms: 1000,
            speed_unit: SpeedUnit::Bytes,
            run_at_startup: false,
            show_overlay: true,
            overlay_x: None,
            overlay_y: None,
            overlay_locked: false,
            overlay_opacity: 90,
            has_shown_welcome: false,
        }
    }
}

impl UserSettings {
    /// Clamp numeric settings to safe bounds and migrate legacy sentinel coordinates.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.poll_interval_ms = self
            .poll_interval_ms
            .clamp(MIN_POLL_INTERVAL_MS, MAX_POLL_INTERVAL_MS);
        self.overlay_opacity = self
            .overlay_opacity
            .clamp(MIN_OVERLAY_OPACITY, MAX_OVERLAY_OPACITY);
        if self.overlay_x == Some(-1) && self.overlay_y == Some(-1) {
            self.overlay_x = None;
            self.overlay_y = None;
        }
        self
    }
}

/// Retrieve the absolute path to the settings file.
#[must_use]
pub fn get_settings_path() -> Option<PathBuf> {
    if let Ok(val) = std::env::var("WSL_TRAFFIC_SETTINGS") {
        Some(PathBuf::from(val))
    } else if cfg!(test) {
        Some(std::env::temp_dir().join("wsl_traffic_settings_test.json"))
    } else {
        ProjectDirs::from("com", "wsl-traffic-monitor", "WSL Traffic Monitor")
            .map(|proj| proj.config_dir().join("settings.json"))
    }
}

/// Load user settings if the settings file exists and parses cleanly.
/// Returns `None` when the file is missing, unreadable, or invalid.
#[must_use]
pub fn load_settings_if_exists() -> Option<UserSettings> {
    let path = get_settings_path()?;
    if !path.exists() {
        return None;
    }
    let content = fs::read_to_string(path).ok()?;
    let settings = serde_json::from_str::<UserSettings>(&content).ok()?;
    Some(settings.sanitized())
}

/// Load user settings from the configuration file. Falls back to defaults on failure or missing file.
#[must_use]
pub fn load_settings() -> UserSettings {
    load_settings_if_exists().unwrap_or_else(|| UserSettings::default().sanitized())
}

/// Retrieve the last modification timestamp of the settings file, if it exists.
#[must_use]
pub fn get_settings_modified_time() -> Option<std::time::SystemTime> {
    let path = get_settings_path()?;
    fs::metadata(path).ok()?.modified().ok()
}

/// Save user settings to the configuration file.
///
/// # Errors
/// Returns an error string if directory creation or file writing fails.
pub fn save_settings(settings: &UserSettings) -> Result<(), StorageError> {
    let Some(path) = get_settings_path() else {
        return Err(StorageError::SettingsPathNotFound);
    };

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let sanitized = settings.clone().sanitized();
    let content = serde_json::to_string_pretty(&sanitized)?;
    fs::write(path, content)?;
    Ok(())
}

// --- HISTORY PERSISTENCE SYSTEM ---

const HOURLY_TABLE: TableDefinition<&str, [u8; 16]> = TableDefinition::new("hourly_usage");
const DAILY_TABLE: TableDefinition<&str, [u8; 16]> = TableDefinition::new("daily_usage");

struct HistoryState {
    pending_up: u64,
    pending_down: u64,
    last_flush: Instant,
}

static HISTORY_STATE: Mutex<Option<HistoryState>> = Mutex::new(None);
// Serializes all redb open/read/write access across the background sampler and UI thread.
static HISTORY_DB_LOCK: Mutex<()> = Mutex::new(());

/// Retrieve the absolute path to the history database.
#[must_use]
pub fn get_history_db_path() -> Option<PathBuf> {
    if let Ok(val) = std::env::var("WSL_TRAFFIC_HISTORY_DB") {
        Some(PathBuf::from(val))
    } else if cfg!(test) {
        Some(std::env::temp_dir().join("wsl_traffic_history_test.redb"))
    } else {
        ProjectDirs::from("com", "wsl-traffic-monitor", "WSL Traffic Monitor")
            .map(|proj| proj.data_dir().join("history.redb"))
    }
}

fn restore_pending_usage(up: u64, down: u64) {
    if up == 0 && down == 0 {
        return;
    }
    let mut lock = HISTORY_STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let state = lock.get_or_insert_with(|| HistoryState {
        pending_up: 0,
        pending_down: 0,
        last_flush: Instant::now(),
    });
    state.pending_up = state.pending_up.saturating_add(up);
    state.pending_down = state.pending_down.saturating_add(down);
}

fn pack_totals(up: u64, down: u64) -> [u8; 16] {
    let mut buf = [0u8; 16];
    buf[..8].copy_from_slice(&up.to_le_bytes());
    buf[8..].copy_from_slice(&down.to_le_bytes());
    buf
}

fn unpack_totals(buf: [u8; 16]) -> (u64, u64) {
    let up = u64::from_le_bytes(buf[..8].try_into().unwrap_or([0u8; 8]));
    let down = u64::from_le_bytes(buf[8..].try_into().unwrap_or([0u8; 8]));
    (up, down)
}

/// Record usage data in memory. Accumulates stats and periodically flushes to the database.
///
/// # Errors
/// Returns an error string if database flush fails.
#[allow(clippy::missing_panics_doc)]
pub fn record_usage(upload_bytes: u64, download_bytes: u64) -> Result<(), StorageError> {
    // Note on Mutex Poison Recovery:
    // Using `into_inner()` on lock poison is acceptable here because `HistoryState` only holds
    // transient, non-critical in-memory upload/download byte counters waiting to be flushed to disk.
    // If a thread panics during buffer accumulation, recovering the inner state prevents application
    // crash without corrupting persistent database integrity. Do NOT copy this pattern into core
    // state-machine locks where invalid memory state could violate system invariants.
    let mut lock = match HISTORY_STATE.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let state = lock.get_or_insert_with(|| HistoryState {
        pending_up: 0,
        pending_down: 0,
        last_flush: Instant::now(),
    });

    state.pending_up += upload_bytes;
    state.pending_down += download_bytes;

    // Flush every 60 seconds
    if state.last_flush.elapsed() >= Duration::from_secs(60) {
        let up = state.pending_up;
        let down = state.pending_down;
        state.pending_up = 0;
        state.pending_down = 0;
        state.last_flush = Instant::now();

        // Release lock before doing blocking disk I/O
        drop(lock);

        if let Err(err) = flush_to_db(up, down) {
            restore_pending_usage(up, down);
            return Err(err);
        }
    }

    Ok(())
}

/// Forcibly flush any pending in-memory accumulated usage metrics to the database.
///
/// # Errors
/// Returns an error string if database write fails.
#[allow(clippy::missing_panics_doc)]
pub fn flush_history() -> Result<(), StorageError> {
    let mut lock = match HISTORY_STATE.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(state) = lock.as_mut() {
        let up = state.pending_up;
        let down = state.pending_down;
        state.pending_up = 0;
        state.pending_down = 0;
        state.last_flush = Instant::now();

        drop(lock);

        if let Err(err) = flush_to_db(up, down) {
            restore_pending_usage(up, down);
            return Err(err);
        }
    }
    Ok(())
}

fn open_or_recover_db(path: &PathBuf) -> Result<Database, StorageError> {
    match Database::create(path) {
        Ok(db) => Ok(db),
        Err(redb::DatabaseError::DatabaseAlreadyOpen) => Err(StorageError::DatabaseOpen(Box::new(
            redb::DatabaseError::DatabaseAlreadyOpen,
        ))),
        Err(err) => {
            if let redb::DatabaseError::Storage(redb::StorageError::Io(ref io_err)) = err {
                if io_err.kind() == std::io::ErrorKind::PermissionDenied
                    || io_err.kind() == std::io::ErrorKind::WouldBlock
                {
                    return Err(StorageError::DatabaseOpen(Box::new(err)));
                }
            }
            let now = time::OffsetDateTime::now_utc();
            let timestamp = format!(
                "{:04}{:02}{:02}_{:02}{:02}{:02}",
                now.year(),
                now.month() as u8,
                now.day(),
                now.hour(),
                now.minute(),
                now.second()
            );
            let bak_filename = format!("history_corrupt_{timestamp}.redb.bak");
            let bak_path = path.with_file_name(bak_filename);
            tracing::warn!(
                "Failed to open history database at {:?} due to {:?}, archiving to {:?}",
                path,
                err,
                bak_path
            );
            let _ = fs::rename(path, bak_path);
            Ok(Database::create(path)?)
        }
    }
}

fn format_hourly_key(dt: time::OffsetDateTime) -> String {
    format!(
        "hourly:{:04}{:02}{:02}{:02}",
        dt.year(),
        dt.month() as u8,
        dt.day(),
        dt.hour()
    )
}

fn format_daily_key(dt: time::OffsetDateTime) -> String {
    format!(
        "daily:{:04}{:02}{:02}",
        dt.year(),
        dt.month() as u8,
        dt.day()
    )
}

/// Return the current UTC key used in the hourly history table (`hourly:YYYYMMDDHH`).
#[must_use]
pub fn current_hourly_key() -> String {
    format_hourly_key(time::OffsetDateTime::now_utc())
}

/// Return the current UTC key used in the daily history table (`daily:YYYYMMDD`).
#[must_use]
pub fn current_daily_key() -> String {
    format_daily_key(time::OffsetDateTime::now_utc())
}

fn flush_to_db(up: u64, down: u64) -> Result<(), StorageError> {
    if up == 0 && down == 0 {
        return Ok(());
    }

    let Some(db_path) = get_history_db_path() else {
        return Err(StorageError::HistoryDbPathNotFound);
    };

    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let _db_guard = HISTORY_DB_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    // Open or recover database
    let db = open_or_recover_db(&db_path)?;
    let write_txn = db.begin_write()?;

    let hour_key = current_hourly_key();
    let day_key = current_daily_key();

    {
        // 1. Update hourly table
        let mut hourly_table = write_txn.open_table(HOURLY_TABLE)?;
        let existing_hourly = hourly_table
            .get(hour_key.as_str())?
            .map_or((0, 0), |v| unpack_totals(v.value()));
        hourly_table.insert(
            hour_key.as_str(),
            &pack_totals(existing_hourly.0 + up, existing_hourly.1 + down),
        )?;

        // 2. Update daily table
        let mut daily_table = write_txn.open_table(DAILY_TABLE)?;
        let existing_daily = daily_table
            .get(day_key.as_str())?
            .map_or((0, 0), |v| unpack_totals(v.value()));
        daily_table.insert(
            day_key.as_str(),
            &pack_totals(existing_daily.0 + up, existing_daily.1 + down),
        )?;
    }

    write_txn.commit()?;
    Ok(())
}

/// Retrieve the hourly history records. Returns a list of `(timestamp_key, upload_bytes, download_bytes)`.
///
/// # Errors
/// Returns an error string if database query fails.
pub fn get_hourly_history(limit: usize) -> Result<Vec<(String, u64, u64)>, StorageError> {
    get_history_from_table(&HOURLY_TABLE, limit)
}

/// Retrieve the daily history records. Returns a list of `(timestamp_key, upload_bytes, download_bytes)`.
///
/// # Errors
/// Returns an error string if database query fails.
pub fn get_daily_history(limit: usize) -> Result<Vec<(String, u64, u64)>, StorageError> {
    get_history_from_table(&DAILY_TABLE, limit)
}

/// Retrieve daily history records falling within the last `days` calendar days (inclusive of today UTC).
///
/// # Errors
/// Returns an error if database query fails.
pub fn get_recent_daily_history(days: u32) -> Result<Vec<(String, u64, u64)>, StorageError> {
    if days == 0 {
        return Ok(Vec::new());
    }
    let now = time::OffsetDateTime::now_utc();
    let today_key = format_daily_key(now);
    let cutoff_key = format_daily_key(now - time::Duration::days(i64::from(days - 1)));
    get_history_range_from_table(&DAILY_TABLE, &cutoff_key, &today_key)
}

/// Retrieve hourly history records falling within the last `hours` clock hours (inclusive of the current UTC hour).
///
/// # Errors
/// Returns an error if database query fails.
pub fn get_recent_hourly_history(hours: u32) -> Result<Vec<(String, u64, u64)>, StorageError> {
    if hours == 0 {
        return Ok(Vec::new());
    }
    let now = time::OffsetDateTime::now_utc();
    let current_key = format_hourly_key(now);
    let cutoff_key = format_hourly_key(now - time::Duration::hours(i64::from(hours - 1)));
    get_history_range_from_table(&HOURLY_TABLE, &cutoff_key, &current_key)
}

fn get_history_range_from_table(
    table_def: &TableDefinition<&str, [u8; 16]>,
    min_key: &str,
    max_key: &str,
) -> Result<Vec<(String, u64, u64)>, StorageError> {
    let mut rows = get_history_from_table(table_def, usize::MAX)?;
    rows.retain(|(key, _, _)| key.as_str() >= min_key && key.as_str() <= max_key);
    Ok(rows)
}

fn get_history_from_table(
    table_def: &TableDefinition<&str, [u8; 16]>,
    limit: usize,
) -> Result<Vec<(String, u64, u64)>, StorageError> {
    let Some(db_path) = get_history_db_path() else {
        return Ok(Vec::new());
    };

    let _db_guard = HISTORY_DB_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    if !db_path.exists() {
        return Ok(Vec::new());
    }

    let db = match Database::open(&db_path) {
        Ok(db) => db,
        Err(e) => {
            tracing::warn!(
                "Could not open history database for reading at {:?}: {e}",
                db_path
            );
            return Ok(Vec::new());
        }
    };
    let read_txn = db.begin_read()?;

    let Ok(table) = read_txn.open_table(*table_def) else {
        return Ok(Vec::new());
    };

    let mut results = Vec::new();
    let range = table.iter()?;
    for item in range {
        let (key, val) = item?;
        let (up, down) = unpack_totals(val.value());
        results.push((key.value().to_string(), up, down));
    }

    // Sort by key (chronological)
    results.sort_by(|a, b| a.0.cmp(&b.0));

    // Limit to the last N items
    if results.len() > limit {
        let drain_len = results.len() - limit;
        results.drain(0..drain_len);
    }

    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_load_save() {
        let settings = UserSettings {
            poll_interval_ms: 2000,
            speed_unit: SpeedUnit::Bits,
            run_at_startup: true,
            ..UserSettings::default()
        };
        let serialized = serde_json::to_string(&settings).unwrap();
        let deserialized: UserSettings = serde_json::from_str(&serialized).unwrap();
        assert_eq!(settings, deserialized);
    }

    #[test]
    fn test_history_packing() {
        let packed = pack_totals(100, 200);
        let (up, down) = unpack_totals(packed);
        assert_eq!(up, 100);
        assert_eq!(down, 200);
    }

    #[test]
    fn test_history_db_operations() {
        let temp_dir = std::env::temp_dir();
        let db_path = temp_dir.join("test_history.redb");
        if db_path.exists() {
            let _ = std::fs::remove_file(&db_path);
        }

        let db = Database::create(&db_path).unwrap();
        let write_txn = db.begin_write().unwrap();
        {
            let mut table = write_txn.open_table(HOURLY_TABLE).unwrap();
            table
                .insert("hourly:2026071900", &pack_totals(500, 600))
                .unwrap();
        }
        write_txn.commit().unwrap();

        let read_txn = db.begin_read().unwrap();
        let table = read_txn.open_table(HOURLY_TABLE).unwrap();
        let val = table.get("hourly:2026071900").unwrap().unwrap().value();
        let (up, down) = unpack_totals(val);
        assert_eq!(up, 500);
        assert_eq!(down, 600);

        let _ = std::fs::remove_file(&db_path);
    }

    static TEST_ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn test_settings_sanitized_and_legacy_migration() {
        let clamped = UserSettings {
            poll_interval_ms: 0,
            overlay_opacity: 10,
            overlay_x: Some(-1),
            overlay_y: Some(-1),
            ..UserSettings::default()
        }
        .sanitized();
        assert_eq!(clamped.poll_interval_ms, MIN_POLL_INTERVAL_MS);
        assert_eq!(clamped.overlay_opacity, MIN_OVERLAY_OPACITY);
        assert_eq!(clamped.overlay_x, None);
        assert_eq!(clamped.overlay_y, None);

        let upper = UserSettings {
            poll_interval_ms: 999_999,
            overlay_opacity: 200,
            overlay_x: Some(-1920),
            overlay_y: Some(-200),
            ..UserSettings::default()
        }
        .sanitized();
        assert_eq!(upper.poll_interval_ms, MAX_POLL_INTERVAL_MS);
        assert_eq!(upper.overlay_opacity, MAX_OVERLAY_OPACITY);
        assert_eq!(upper.overlay_x, Some(-1920));
        assert_eq!(upper.overlay_y, Some(-200));

        // Legacy JSON with -1 sentinel deserializes and migrates via sanitized()
        let legacy_json = r#"{
            "poll_interval_ms": 1000,
            "speed_unit": "Bytes",
            "run_at_startup": false,
            "overlay_x": -1,
            "overlay_y": -1
        }"#;
        let parsed: UserSettings = serde_json::from_str(legacy_json).unwrap();
        let migrated = parsed.sanitized();
        assert_eq!(migrated.overlay_x, None);
        assert_eq!(migrated.overlay_y, None);
        assert!(!migrated.has_shown_welcome);
    }

    #[test]
    fn test_open_or_recover_db_archives_corrupt_file() {
        let temp_dir = std::env::temp_dir().join(format!(
            "wsl_traffic_corrupt_test_{}_{}",
            std::process::id(),
            time::OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("history.redb");
        std::fs::write(&db_path, b"not a valid redb file").unwrap();

        let db = open_or_recover_db(&db_path).unwrap();
        drop(db);

        let has_backup = std::fs::read_dir(&temp_dir).unwrap().flatten().any(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("history_corrupt_") && name.ends_with(".redb.bak")
        });
        assert!(has_backup, "expected corrupt DB to be archived as .bak");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_open_or_recover_db_does_not_destroy_locked_db() {
        let temp_dir = std::env::temp_dir().join(format!(
            "wsl_traffic_locked_test_{}_{}",
            std::process::id(),
            time::OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("history.redb");

        let held_db = Database::create(&db_path).unwrap();
        let err = open_or_recover_db(&db_path).unwrap_err();
        assert!(matches!(err, StorageError::DatabaseOpen(_)));
        drop(held_db);

        let has_backup = std::fs::read_dir(&temp_dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".bak"));
        assert!(!has_backup, "locked DB must not be archived as corrupt");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    #[allow(unsafe_code)]
    fn test_record_and_flush_history_roundtrip() {
        let _guard = TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let temp_dir = std::env::temp_dir().join(format!(
            "wsl_traffic_roundtrip_test_{}_{}",
            std::process::id(),
            time::OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("history.redb");

        // Drain any pending state from prior operations before switching DB path
        if let Ok(mut lock) = HISTORY_STATE.lock() {
            *lock = None;
        }

        unsafe {
            std::env::set_var("WSL_TRAFFIC_HISTORY_DB", &db_path);
        }

        record_usage(1234, 5678).unwrap();
        flush_history().unwrap();

        let hourly = get_hourly_history(10).unwrap();
        let daily = get_daily_history(10).unwrap();
        assert_eq!(hourly.len(), 1);
        assert_eq!(hourly[0].1, 1234);
        assert_eq!(hourly[0].2, 5678);
        assert_eq!(daily.len(), 1);
        assert_eq!(daily[0].1, 1234);
        assert_eq!(daily[0].2, 5678);

        unsafe {
            std::env::remove_var("WSL_TRAFFIC_HISTORY_DB");
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    #[allow(unsafe_code)]
    fn test_recent_calendar_window_filters_stale_entries() {
        let _guard = TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let temp_dir = std::env::temp_dir().join(format!(
            "wsl_traffic_window_test_{}_{}",
            std::process::id(),
            time::OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("history.redb");

        let now = time::OffsetDateTime::now_utc();
        let stale_day = format_daily_key(now - time::Duration::days(30));
        let today_day = format_daily_key(now);
        let stale_hour = format_hourly_key(now - time::Duration::hours(48));
        let current_hour = format_hourly_key(now);

        {
            let db = Database::create(&db_path).unwrap();
            let write_txn = db.begin_write().unwrap();
            {
                let mut daily = write_txn.open_table(DAILY_TABLE).unwrap();
                daily
                    .insert(stale_day.as_str(), &pack_totals(999, 999))
                    .unwrap();
                daily
                    .insert(today_day.as_str(), &pack_totals(100, 200))
                    .unwrap();

                let mut hourly = write_txn.open_table(HOURLY_TABLE).unwrap();
                hourly
                    .insert(stale_hour.as_str(), &pack_totals(888, 888))
                    .unwrap();
                hourly
                    .insert(current_hour.as_str(), &pack_totals(10, 20))
                    .unwrap();
            }
            write_txn.commit().unwrap();
        }

        unsafe {
            std::env::set_var("WSL_TRAFFIC_HISTORY_DB", &db_path);
        }

        let recent_daily = get_recent_daily_history(7).unwrap();
        assert_eq!(recent_daily, vec![(today_day, 100, 200)]);

        let recent_hourly = get_recent_hourly_history(24).unwrap();
        assert_eq!(recent_hourly, vec![(current_hour, 10, 20)]);

        unsafe {
            std::env::remove_var("WSL_TRAFFIC_HISTORY_DB");
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
