use std::time::Duration;

/// Converts a cumulative engine game time to the legacy timer's ticks.
///
/// A game second corresponds to five eighths of a script tick. Pass elapsed
/// game time after the engine's pause and speed controls, and round down so a
/// task never wakes before its deadline. Converting the cumulative time retains
/// sub-tick progress across calls.
pub fn legacy_script_ticks(game_elapsed: Duration) -> u64 {
    // Scaling Duration::MAX by five eighths ticks per second still fits in u64.
    (game_elapsed.as_nanos() * 5 / 8_000_000_000) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_elapsed_time_uses_the_installed_tick_scale() {
        assert_eq!(legacy_script_ticks(Duration::from_millis(1_599)), 0);
        assert_eq!(legacy_script_ticks(Duration::from_millis(1_600)), 1);
        assert_eq!(legacy_script_ticks(Duration::from_secs(60)), 37);
        assert_eq!(legacy_script_ticks(Duration::from_secs(3_600)), 2_250);
        assert_eq!(legacy_script_ticks(Duration::from_secs(86_400)), 54_000);
        assert_eq!(legacy_script_ticks(Duration::MAX), u64::MAX / 8 * 5 + 4);
    }
}
