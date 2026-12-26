//! Keep a requested game speed in an unattended live session.
//!
//! The game can ignore a speed command during a transition, and some of its
//! events lower the speed. The setting therefore compares the game's own
//! speed after every step with the requested one, and yields to the user.

use std::ffi::OsStr;

use anyhow::{ensure, Result};

const VARIABLE: &str = "OPENHOOD_LIVE_SPEED";
const PAUSE: i32 = 0;

/// Steps in which a click or key can still change the speed through the
/// game's own interface: the running step may have read its input already,
/// and then the next one handles it.
const INPUT_STEPS: u8 = 2;

/// Reads the value of `OPENHOOD_LIVE_SPEED`: the speed to keep and a message
/// about an ignored value. A P01 measurement sets its own speed, so a valid
/// request stops it before it starts.
pub(crate) fn requested(
    value: Option<&OsStr>,
    measured: bool,
) -> Result<(Option<i32>, Option<String>)> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok((None, None));
    };
    let speed = match value.to_str() {
        Some("1") => 1,
        Some("2") => 2,
        Some("3") => 3,
        _ => {
            let warning = format!("{VARIABLE}={value:?} is ignored: expected 1, 2 or 3");
            return Ok((None, Some(warning)));
        }
    };
    ensure!(
        !measured,
        "{VARIABLE} cannot be combined with the P01 measurement, which sets its own speed"
    );
    Ok((Some(speed), None))
}

/// The speed to keep. Without a request it reads and sends nothing.
#[derive(Default)]
pub(super) struct KeptSpeed {
    requested: Option<i32>,
    /// The game's speed after the last completed step.
    seen: Option<i32>,
    /// The game has run at the requested speed. From then on it may run
    /// faster on its own; only a lower speed is corrected.
    reached: bool,
    input_steps: u8,
}

impl KeptSpeed {
    pub(super) fn new(requested: Option<i32>) -> Self {
        Self {
            requested,
            ..Default::default()
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.requested.is_some()
    }

    /// Notes a click or key that the game's interface took and may turn into
    /// a speed.
    pub(super) fn input(&mut self) {
        self.input_steps = INPUT_STEPS;
    }

    /// A speed key of the window. A pause toggle keeps the setting.
    pub(super) fn pressed(&mut self, speed: i32) {
        if speed > PAUSE {
            self.release();
        }
    }

    /// Takes the game's speed after a completed step. A lower speed right
    /// after interface input is the user's choice, except on leaving a pause:
    /// key 0 or a closed dialog restores a speed that nobody chose.
    pub(super) fn observe(&mut self, current: i32) {
        let Some(requested) = self.requested else {
            return;
        };
        let before = self.seen.replace(current);
        let input = self.input_steps > 0;
        self.input_steps = self.input_steps.saturating_sub(1);
        if before == Some(current) {
            return;
        }
        if current == PAUSE {
            if !self.reached {
                log(format_args!("speed {requested} waits: the game is paused"));
            }
        } else if !self.differs(current, requested) {
            if !self.reached {
                self.reached = true;
                log(format_args!("speed {requested} is in effect"));
            }
        } else if input && before.is_some_and(|before| before != PAUSE) {
            self.release();
        } else {
            log(format_args!(
                "the game runs at speed {current}, requesting {requested}"
            ));
        }
    }

    /// The command for a step without a speed key, or -1. It repeats each
    /// step until the game accepts it, and never answers a pause.
    pub(super) fn command(&self) -> i32 {
        match (self.requested, self.seen) {
            (Some(requested), Some(current))
                if current != PAUSE && self.differs(current, requested) =>
            {
                requested
            }
            _ => -1,
        }
    }

    fn differs(&self, current: i32, requested: i32) -> bool {
        if self.reached {
            current < requested
        } else {
            current != requested
        }
    }

    fn release(&mut self) {
        if let Some(requested) = self.requested.take() {
            log(format_args!(
                "speed {requested} is released: the user chose another one"
            ));
        }
    }
}

fn log(message: std::fmt::Arguments) {
    println!("BOOT_STAGE\t{VARIABLE}: {message}");
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::{
        step::{self, SpeedKeys},
        Surface, WindowDriver,
    };
    use super::*;
    use std::sync::{Arc, Mutex};

    /// The part of the game's speed control that the window depends on.
    pub(in super::super) struct Game {
        pub(in super::super) speed: i32,
        /// The speed that a second pause command restores.
        resume: i32,
        locked: bool,
        /// What the game itself sets during the next step.
        pub(in super::super) then: Option<i32>,
        /// The game leaves the live scene during the next step.
        pub(in super::super) leaves: bool,
        /// Commands received, `-1` included.
        pub(in super::super) commands: Vec<i32>,
        /// How often the game heard that its window is closed.
        pub(in super::super) quits: u32,
    }

    impl Game {
        pub(in super::super) fn new() -> Self {
            Self {
                speed: 1,
                resume: 1,
                then: None,
                locked: false,
                leaves: false,
                commands: Vec::new(),
                quits: 0,
            }
        }

        fn sent(&self) -> Vec<i32> {
            let sent = self.commands.iter().copied();
            sent.filter(|&speed| speed != -1).collect()
        }
    }

    impl WindowDriver for Game {
        fn advance(&mut self, speed: i32) -> Result<i64> {
            self.commands.push(speed);
            match speed {
                -1 => {}
                _ if self.locked => {}
                0 if self.speed == 0 => self.speed = self.resume,
                0 => self.resume = std::mem::replace(&mut self.speed, 0),
                _ => self.speed = speed,
            }
            self.speed = self.then.take().unwrap_or(self.speed);
            Ok(self.commands.len() as i64)
        }

        fn current_speed(&mut self) -> Result<i32> {
            Ok(self.speed)
        }

        fn selected_actor(&mut self) -> Result<Option<u64>> {
            Ok(None)
        }

        fn ask_to_quit(&mut self) -> Result<()> {
            self.quits += 1;
            Ok(())
        }

        fn ended(&mut self) -> Result<bool> {
            Ok(self.leaves)
        }
    }

    impl WindowDriver for Arc<Mutex<Game>> {
        fn advance(&mut self, speed: i32) -> Result<i64> {
            self.lock().unwrap().advance(speed)
        }

        fn current_speed(&mut self) -> Result<i32> {
            self.lock().unwrap().current_speed()
        }

        fn selected_actor(&mut self) -> Result<Option<u64>> {
            Ok(None)
        }

        fn ask_to_quit(&mut self) -> Result<()> {
            self.lock().unwrap().ask_to_quit()
        }

        fn ended(&mut self) -> Result<bool> {
            self.lock().unwrap().ended()
        }
    }

    fn keeping(speed: i32) -> SpeedKeys {
        let mut keys = SpeedKeys::default();
        keys.kept = KeptSpeed::new(Some(speed));
        keys
    }

    /// Step boundaries of `LiveApp::frame`.
    fn steps(keys: &mut SpeedKeys, game: &mut Game, count: usize) {
        for _ in 0..count {
            game.advance(keys.next()).unwrap();
            if keys.kept.is_active() {
                keys.kept.observe(game.speed);
            }
        }
    }

    #[test]
    fn the_first_step_reports_the_speed_and_the_next_one_changes_it() -> Result<()> {
        extern "system" fn no_display(_: u32, _: u32, _: u32, _: u8) {}
        let surface = Surface::new(7, no_display);
        let (mut link, server) = step::pair();
        let mut game = Game::new();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let mut keys = keeping(3);
                for _ in 0..4 {
                    let speed = keys.next();
                    link.launch(speed, false, keys.kept.is_active()).unwrap();
                    let done = loop {
                        if let Some(done) = link.poll().unwrap() {
                            break done;
                        }
                        std::thread::yield_now();
                    };
                    keys.kept.observe(done.speed.unwrap());
                }
            });
            server.serve(&mut game, &surface, None)
        })?;
        assert_eq!(game.commands, [-1, 3, -1, -1]);
        assert_eq!(game.speed, 3);
        Ok(())
    }

    #[test]
    fn a_command_lost_in_a_transition_is_sent_until_the_game_takes_it() {
        let (mut keys, mut game) = (keeping(2), Game::new());
        game.locked = true;
        steps(&mut keys, &mut game, 5);
        assert_eq!(game.speed, 1);
        game.locked = false;
        steps(&mut keys, &mut game, 2);
        assert_eq!(game.speed, 2);
        let sent = game.sent().len();
        steps(&mut keys, &mut game, 5);
        assert_eq!(game.sent().len(), sent, "a reached speed is not repeated");
    }

    #[test]
    fn the_start_also_lowers_a_faster_saved_speed() {
        let (mut keys, mut game) = (keeping(1), Game::new());
        game.speed = 3;
        steps(&mut keys, &mut game, 3);
        assert_eq!(game.speed, 1);
        // Later the game may run faster on its own, as when all Sims sleep.
        game.speed = 3;
        steps(&mut keys, &mut game, 3);
        assert_eq!((game.speed, game.sent()), (3, vec![1]));
    }

    #[test]
    fn a_speed_the_game_lowered_is_requested_again() {
        let (mut keys, mut game) = (keeping(3), Game::new());
        steps(&mut keys, &mut game, 3);
        for lowered in [1, 2] {
            game.speed = lowered;
            steps(&mut keys, &mut game, 3);
            assert_eq!(game.speed, 3);
        }
        assert_eq!(game.sent(), [3, 3, 3]);
    }

    #[test]
    fn a_pause_is_never_lifted() {
        let (mut keys, mut game) = (keeping(3), Game::new());
        game.speed = 0;
        steps(&mut keys, &mut game, 5);
        assert!(game.sent().is_empty(), "a pause at start-up");
        game.speed = 1;
        steps(&mut keys, &mut game, 3);
        // The user's own pause, then the game resumes at a lower speed.
        keys.press(0);
        steps(&mut keys, &mut game, 5);
        assert_eq!((game.speed, game.sent()), (0, vec![3, 0]));
        game.speed = 1;
        steps(&mut keys, &mut game, 3);
        assert_eq!(game.speed, 3);
    }

    #[test]
    fn a_speed_key_of_the_user_ends_the_setting() {
        let (mut keys, mut game) = (keeping(3), Game::new());
        steps(&mut keys, &mut game, 3);
        game.speed = 1;
        // Pressed during the step whose result would repeat the command.
        keys.press(2);
        steps(&mut keys, &mut game, 5);
        assert_eq!((game.speed, game.sent()), (2, vec![3, 2]));
        assert!(!keys.kept.is_active());
        game.speed = 1;
        steps(&mut keys, &mut game, 5);
        assert_eq!(game.speed, 1);
    }

    #[test]
    fn a_speed_chosen_in_the_game_interface_ends_the_setting() {
        let (mut keys, mut game) = (keeping(3), Game::new());
        steps(&mut keys, &mut game, 3);
        // Input that changes no speed leaves the setting alone.
        keys.kept.input();
        steps(&mut keys, &mut game, 5);
        game.speed = 1;
        steps(&mut keys, &mut game, 3);
        assert_eq!(game.speed, 3, "the click was long ago");
        keys.kept.input();
        steps(&mut keys, &mut game, 1);
        // The step after the click dispatches it.
        game.speed = 1;
        steps(&mut keys, &mut game, 5);
        assert_eq!(game.speed, 1);
        assert!(!keys.kept.is_active());
    }

    #[test]
    fn without_a_setting_nothing_is_read_or_sent() {
        let (mut keys, mut game) = (SpeedKeys::default(), Game::new());
        assert!(!keys.kept.is_active());
        steps(&mut keys, &mut game, 5);
        assert_eq!(game.commands, [-1; 5]);
    }

    #[test]
    fn only_one_two_and_three_are_accepted() {
        let read = |value: &str, measured| requested(Some(OsStr::new(value)), measured);
        for (value, speed) in [("1", 1), ("2", 2), ("3", 3)] {
            assert_eq!(read(value, false).unwrap(), (Some(speed), None));
            let error = read(value, true).unwrap_err().to_string();
            assert!(error.contains("OPENHOOD_LIVE_SPEED"), "{error}");
        }
        for value in ["0", "4", "-1", "fast", " 2", "02"] {
            for measured in [false, true] {
                let (speed, warning) = read(value, measured).unwrap();
                assert_eq!(speed, None, "{value}");
                let warning = warning.expect("an invalid value is reported");
                assert!(warning.contains("OPENHOOD_LIVE_SPEED") && warning.contains(value));
            }
        }
        for unset in [None, Some(OsStr::new(""))] {
            assert_eq!(requested(unset, false).unwrap(), (None, None));
            assert_eq!(requested(unset, true).unwrap(), (None, None));
        }
    }
}
