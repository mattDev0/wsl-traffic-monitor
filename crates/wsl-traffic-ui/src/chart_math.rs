//! Platform-neutral sparkline buffer and history formatting helpers for the UI.
#![cfg_attr(not(windows), allow(dead_code))]

/// Number of samples retained in the overlay live sparkline.
pub const SPARKLINE_CAPACITY: usize = 48;

/// Minimum vertical scale ceiling (10 KiB/s) so idle background chatter does not fill the chart.
pub const SPARKLINE_MIN_CEILING_BPS: f64 = 10.0 * 1024.0;

/// Fixed-capacity ring buffer storing recent download and upload speeds in bytes/sec.
#[derive(Clone, Debug)]
pub struct SparklineBuffer {
    down: [f64; SPARKLINE_CAPACITY],
    up: [f64; SPARKLINE_CAPACITY],
    head: usize,
    len: usize,
}

impl Default for SparklineBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl SparklineBuffer {
    /// Create an empty sparkline ring buffer.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            down: [0.0; SPARKLINE_CAPACITY],
            up: [0.0; SPARKLINE_CAPACITY],
            head: 0,
            len: 0,
        }
    }

    /// Push a new `(download_bps, upload_bps)` sample, sanitizing negative or non-finite values.
    pub fn push(&mut self, down_bps: f64, up_bps: f64) {
        let clean_down = if down_bps.is_finite() && down_bps > 0.0 {
            down_bps
        } else {
            0.0
        };
        let clean_up = if up_bps.is_finite() && up_bps > 0.0 {
            up_bps
        } else {
            0.0
        };

        self.down[self.head] = clean_down;
        self.up[self.head] = clean_up;
        self.head = (self.head + 1) % SPARKLINE_CAPACITY;
        if self.len < SPARKLINE_CAPACITY {
            self.len += 1;
        }
    }

    /// Iterate over retained samples from oldest to newest.
    pub fn iter_oldest_to_newest(&self) -> impl Iterator<Item = (f64, f64)> + '_ {
        let start = if self.len < SPARKLINE_CAPACITY {
            0
        } else {
            self.head
        };
        (0..self.len).map(move |i| {
            let idx = (start + i) % SPARKLINE_CAPACITY;
            (self.down[idx], self.up[idx])
        })
    }

    /// Return the chart ceiling in bytes/sec, floored at [`SPARKLINE_MIN_CEILING_BPS`].
    #[must_use]
    pub fn peak_bps(&self) -> f64 {
        let mut peak = SPARKLINE_MIN_CEILING_BPS;
        for (d, u) in self.iter_oldest_to_newest() {
            peak = peak.max(d).max(u);
        }
        peak
    }

    /// Normalize retained samples into pixel heights in `0..=max_px`.
    /// Returns `(down_heights, up_heights, sample_count)`.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn normalized_heights(
        &self,
        max_px: i32,
    ) -> ([i32; SPARKLINE_CAPACITY], [i32; SPARKLINE_CAPACITY], usize) {
        let mut down_out = [0i32; SPARKLINE_CAPACITY];
        let mut up_out = [0i32; SPARKLINE_CAPACITY];
        if max_px <= 0 || self.len == 0 {
            return (down_out, up_out, 0);
        }

        let ceiling = self.peak_bps();
        let max_f = f64::from(max_px);

        for (i, (d, u)) in self.iter_oldest_to_newest().enumerate() {
            let dh = ((d / ceiling) * max_f).round().clamp(0.0, max_f) as i32;
            let uh = ((u / ceiling) * max_f).round().clamp(0.0, max_f) as i32;
            down_out[i] = dh;
            up_out[i] = uh;
        }

        (down_out, up_out, self.len)
    }
}

/// Format a byte total into human-readable binary units (`B`, `KiB`, `MiB`, `GiB`, `TiB`).
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn format_bytes_human(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;

    let b = bytes as f64;
    if b >= TIB {
        format!("{:.2} TiB", b / TIB)
    } else if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.2} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.2} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Format a `redb` history key (`daily:YYYYMMDD` or `hourly:YYYYMMDDHH`) for display.
#[must_use]
pub fn format_history_key(key: &str) -> String {
    if let Some(rest) = key.strip_prefix("daily:") {
        if rest.len() == 8 && rest.is_ascii() {
            return format!("{}-{}-{}", &rest[0..4], &rest[4..6], &rest[6..8]);
        }
    } else if let Some(rest) = key.strip_prefix("hourly:") {
        if rest.len() == 10 && rest.is_ascii() {
            return format!("{}-{} {}:00", &rest[4..6], &rest[6..8], &rest[8..10]);
        }
    }
    key.to_string()
}

/// Aggregated usage summary for a history window view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistorySummary {
    /// Download bytes for the highlighted bucket (`today_key`).
    pub today_down: u64,
    /// Upload bytes for the highlighted bucket (`today_key`).
    pub today_up: u64,
    /// Total download bytes across all rows in the period.
    pub period_down: u64,
    /// Total upload bytes across all rows in the period.
    pub period_up: u64,
    /// Highest combined (`upload + download`) bytes of any single bucket.
    pub peak_total: u64,
    /// Human-readable label of the peak bucket.
    pub peak_label: String,
}

/// Summarize `(key, upload_bytes, download_bytes)` history rows against `today_key`.
#[must_use]
pub fn summarize_history(rows: &[(String, u64, u64)], today_key: &str) -> HistorySummary {
    let mut today_down = 0u64;
    let mut today_up = 0u64;
    let mut period_down = 0u64;
    let mut period_up = 0u64;
    let mut peak_total = 0u64;
    let mut peak_label = "—".to_string();

    for (key, up, down) in rows {
        if key == today_key {
            today_up = *up;
            today_down = *down;
        }
        period_up = period_up.saturating_add(*up);
        period_down = period_down.saturating_add(*down);

        let total = up.saturating_add(*down);
        if total > peak_total {
            peak_total = total;
            peak_label = format_history_key(key);
        }
    }

    HistorySummary {
        today_down,
        today_up,
        period_down,
        period_up,
        peak_total,
        peak_label,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sparkline_buffer_wrap_and_sanitization() {
        let mut buf = SparklineBuffer::new();
        buf.push(-50.0, f64::NAN);
        assert_eq!(
            buf.iter_oldest_to_newest().collect::<Vec<_>>(),
            vec![(0.0, 0.0)]
        );

        for i in 1..=(SPARKLINE_CAPACITY + 5) {
            #[allow(clippy::cast_precision_loss)]
            let v = i as f64 * 1024.0;
            buf.push(v, v * 0.5);
        }

        let collected: Vec<_> = buf.iter_oldest_to_newest().collect();
        assert_eq!(collected.len(), SPARKLINE_CAPACITY);
        // Oldest should be sample 6, newest should be sample 53
        assert!((collected[0].0 - 6.0 * 1024.0).abs() < 1e-6);
        assert!((collected[SPARKLINE_CAPACITY - 1].0 - 53.0 * 1024.0).abs() < 1e-6);
    }

    #[test]
    fn test_sparkline_floor_and_normalized_heights() {
        let mut buf = SparklineBuffer::new();
        buf.push(512.0, 256.0);
        // Floor is 10 KiB/s, so peak_bps stays at SPARKLINE_MIN_CEILING_BPS
        assert!((buf.peak_bps() - SPARKLINE_MIN_CEILING_BPS).abs() < 1e-6);

        let (down_h, up_h, count) = buf.normalized_heights(20);
        assert_eq!(count, 1);
        assert_eq!(down_h[0], 1);
        assert_eq!(up_h[0], 1);

        // Push a 100 KiB/s sample -> becomes full bar height (20 px)
        buf.push(100.0 * 1024.0, 50.0 * 1024.0);
        let (down_h2, up_h2, count2) = buf.normalized_heights(20);
        assert_eq!(count2, 2);
        assert_eq!(down_h2[1], 20);
        assert_eq!(up_h2[1], 10);
    }

    #[test]
    fn test_format_bytes_human_and_history_keys() {
        assert_eq!(format_bytes_human(512), "512 B");
        assert_eq!(format_bytes_human(2048), "2.00 KiB");
        assert_eq!(format_bytes_human(5 * 1024 * 1024), "5.00 MiB");
        assert_eq!(format_bytes_human(3 * 1024 * 1024 * 1024), "3.00 GiB");

        assert_eq!(format_history_key("daily:20261128"), "2026-11-28");
        assert_eq!(format_history_key("hourly:2026112814"), "11-28 14:00");
        assert_eq!(format_history_key("custom"), "custom");
    }

    #[test]
    fn test_summarize_history() {
        let rows = vec![
            ("daily:20261126".to_string(), 100, 300),
            ("daily:20261127".to_string(), 500, 1500),
            ("daily:20261128".to_string(), 200, 400),
        ];
        let summary = summarize_history(&rows, "daily:20261128");
        assert_eq!(summary.today_up, 200);
        assert_eq!(summary.today_down, 400);
        assert_eq!(summary.period_up, 800);
        assert_eq!(summary.period_down, 2200);
        assert_eq!(summary.peak_total, 2000);
        assert_eq!(summary.peak_label, "2026-11-27");
    }
}
