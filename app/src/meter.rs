//! The meter scale: peaks in dBFS, mapped to 0..1 across the display.
//!
//! A linear amplitude scale is useless for speech: normal speech peaks around
//! 0.05..0.2 linear, which is only a few percent of the bar. The bar is linear
//! in dBFS instead, from -54 dBFS (empty) to -6 dBFS (full), so speech sits in
//! the middle and a shout reaches the red end.

/// Below this the meter shows nothing, so the idle noise floor does not flicker.
pub const FLOOR_DBFS: f32 = -54.0;
/// Full scale.
pub const CEIL_DBFS: f32 = -6.0;
/// Yellow starts here.
pub const YELLOW_DBFS: f32 = -18.0;
/// Red starts here.
pub const RED_DBFS: f32 = -9.0;
/// How long the peak segment stays up.
pub const PEAK_HOLD_MS: u64 = 800;
/// Time constant of the decay, in the dB domain.
const DECAY_SECONDS: f32 = 0.3;

/// Peak amplitude (0..1 linear) as dBFS. Silence is -120 dBFS.
pub fn dbfs(peak: f32) -> f32 {
    if peak <= 0.0 {
        -120.0
    } else {
        20.0 * peak.log10()
    }
}

/// Where a peak sits on the bar, 0..1, linear in dBFS.
pub fn position(peak: f32) -> f32 {
    position_db(dbfs(peak))
}

/// Where a dBFS value sits on the bar, 0..1.
pub fn position_db(db: f32) -> f32 {
    ((db - FLOOR_DBFS) / (CEIL_DBFS - FLOOR_DBFS)).clamp(0.0, 1.0)
}

/// Gradient stop for yellow, as a 0..1 position.
pub fn yellow_position() -> f32 {
    position_db(YELLOW_DBFS)
}

/// Gradient stop for red, as a 0..1 position.
pub fn red_position() -> f32 {
    position_db(RED_DBFS)
}

/// Smoothing and peak hold, in display positions (linear in dB, so this is a
/// decay in the dB domain).
#[derive(Debug, Clone)]
pub struct MeterDisplay {
    level: f32,
    peak: f32,
    hold_until_ms: u64,
    last_ms: u64,
}

impl Default for MeterDisplay {
    fn default() -> Self {
        Self {
            level: 0.0,
            peak: 0.0,
            hold_until_ms: 0,
            last_ms: 0,
        }
    }
}

impl MeterDisplay {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one mapped position; returns `(level, peak)` to draw.
    pub fn update(&mut self, position: f32, now_ms: u64) -> (f32, f32) {
        let position = position.clamp(0.0, 1.0);
        let dt = (now_ms.saturating_sub(self.last_ms)) as f32 / 1000.0;
        let dt = dt.clamp(0.0, 0.2);
        self.last_ms = now_ms;

        if position >= self.level {
            self.level = position;
        } else {
            self.level = position.max(self.level * (-dt / DECAY_SECONDS).exp());
        }

        if position >= self.peak {
            self.peak = position;
            self.hold_until_ms = now_ms + PEAK_HOLD_MS;
        } else if now_ms >= self.hold_until_ms {
            // Fall after the hold, still in the dB domain.
            self.peak = (self.peak - dt * 1.5).max(self.level);
        }
        (self.level, self.peak)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak_at(db: f32) -> f32 {
        10f32.powf(db / 20.0)
    }

    #[test]
    fn positions_match_the_dbfs_scale() {
        let cases = [
            (-60.0, 0.0),
            (-54.0, 0.0),
            (-30.0, 0.5),
            (-18.0, 0.75),
            (-9.0, 0.9375),
            (-6.0, 1.0),
            (0.0, 1.0),
        ];
        for (db, expected) in cases {
            let position = position(peak_at(db));
            assert!(
                (position - expected).abs() < 0.001,
                "{db} dBFS mapped to {position}, expected {expected}"
            );
        }
    }

    #[test]
    fn silence_and_below_the_floor_are_empty() {
        assert_eq!(position(0.0), 0.0);
        assert_eq!(position(1e-9), 0.0);
        assert_eq!(dbfs(0.0), -120.0);
    }

    #[test]
    fn gradient_stops_follow_the_scale() {
        assert!((yellow_position() - 0.75).abs() < 0.001);
        assert!((red_position() - 0.9375).abs() < 0.001);
    }

    #[test]
    fn attack_is_instant_and_decay_is_slow() {
        let mut meter = MeterDisplay::new();
        assert_eq!(meter.update(0.8, 1_000), (0.8, 0.8));

        // 500 ms of silence: one decay time constant is ~300 ms.
        let mut level = 0.8;
        for now in (1_040..=1_500).step_by(40) {
            (level, _) = meter.update(0.0, now);
        }
        assert!(level < 0.3, "decays in about 300 ms: {level}");

        // The peak stays up for its 800 ms hold.
        let (_, peak) = meter.update(0.0, 1_700);
        assert!(peak > 0.7, "{peak}");

        // And catches down to the level afterwards.
        let mut peak = 0.8;
        for now in (1_740..=2_500).step_by(40) {
            (level, peak) = meter.update(0.0, now);
        }
        assert!(peak <= level + 0.001, "{peak} {level}");
    }
}
