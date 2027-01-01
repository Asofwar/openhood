//! A developer request for scripted input in an unattended live session.
//!
//! The script takes the place of the events that winit reports for the window.
//! Everything behind that place, from egui to the game's own interface, gets
//! them the way it gets a user's.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{bail, ensure, Context, Result};
use eframe::egui::{self, Event, Key, Modifiers, PointerButton};

pub(super) const VARIABLE: &str = "OPENHOOD_LIVE_INPUT";

/// Ten minutes between two actions: longer waits are mistakes.
const MAX_DELAY_MS: u64 = 600_000;
/// How long a `play` line waits for the game.
const PLAY_LIMIT: Duration = Duration::from_secs(300);

/// A checked input script.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct LiveInput {
    /// Pictures are saved here, beside the script.
    folder: PathBuf,
    steps: Vec<Step>,
}

#[derive(Debug, PartialEq)]
struct Step {
    /// The least time after the previous action.
    delay: Duration,
    /// The line of the script, for the log.
    text: String,
    action: Action,
}

#[derive(Debug, PartialEq)]
enum Action {
    /// A place in the window, in physical pixels like those of a picture.
    Move([f32; 2]),
    Button(PointerButton, bool),
    /// Notches, positive away from the user.
    Wheel(f32),
    Key(Key, bool),
    Modifier(Modifiers, bool),
    /// Characters as the keyboard gives them, one after the other.
    Text(String),
    Picture(String),
    /// Waits until the game can be played.
    Play,
    /// What the close button of the window and Alt+F4 do for a player.
    CloseButton,
    /// Ends the session at once.
    Close,
}

/// Reads the script that `OPENHOOD_LIVE_INPUT` names and a message about an
/// ignored one. A P01 measurement must run the saved household undisturbed, so
/// a valid script stops it before it starts.
pub(crate) fn requested(
    value: Option<&OsStr>,
    measured: bool,
) -> Result<(Option<LiveInput>, Option<String>)> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok((None, None));
    };
    let input = match read(Path::new(value)) {
        Ok(input) => input,
        Err(error) => {
            let warning = format!("{VARIABLE}={value:?} is ignored: {error:#}");
            return Ok((None, Some(warning)));
        }
    };
    ensure!(
        !measured,
        "{VARIABLE} cannot be combined with the P01 measurement, which must not change the household"
    );
    Ok((Some(input), None))
}

fn read(path: &Path) -> Result<LiveInput> {
    let text = std::fs::read_to_string(path).context("read the script")?;
    Ok(LiveInput {
        folder: path.parent().unwrap_or(Path::new("")).to_owned(),
        steps: parse(&text)?,
    })
}

fn parse(text: &str) -> Result<Vec<Step>> {
    let mut steps = Vec::new();
    let mut placed = false;
    for (index, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let step = parse_step(line).with_context(|| format!("line {}", index + 1))?;
        placed |= matches!(step.action, Action::Move(_));
        ensure!(
            placed || !matches!(step.action, Action::Button(..) | Action::Wheel(_)),
            "line {}: move the mouse first",
            index + 1
        );
        steps.push(step);
    }
    ensure!(!steps.is_empty(), "the script has no action");
    Ok(steps)
}

fn parse_step(line: &str) -> Result<Step> {
    let words: Vec<_> = line.split_whitespace().collect();
    let (delay, words) = words.split_first().context("no delay")?;
    let delay = delay
        .parse()
        .ok()
        .filter(|delay| *delay <= MAX_DELAY_MS)
        .with_context(|| format!("expected 0 to {MAX_DELAY_MS} milliseconds, not {delay}"))?;
    let action = match *words {
        ["move", x, y] => Action::Move([coordinate(x)?, coordinate(y)?]),
        ["down", button] => Action::Button(parse_button(button)?, true),
        ["up", button] => Action::Button(parse_button(button)?, false),
        ["wheel", notches] => Action::Wheel(
            notches
                .parse()
                .ok()
                .filter(|notches: &i8| *notches != 0)
                .context("expected whole wheel notches")?
                .into(),
        ),
        ["press", key] => parse_key(key, true)?,
        ["release", key] => parse_key(key, false)?,
        ["text", ..] if words.len() > 1 => Action::Text(words[1..].join(" ")),
        ["picture", name] => {
            ensure!(
                name.bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
                "expected letters, digits, - and _ in the name of a picture"
            );
            Action::Picture(name.to_owned())
        }
        ["play"] => Action::Play,
        ["close-button"] => Action::CloseButton,
        ["close"] => Action::Close,
        _ => bail!("unknown action {:?}", words.join(" ")),
    };
    Ok(Step {
        delay: Duration::from_millis(delay),
        text: words.join(" "),
        action,
    })
}

fn coordinate(text: &str) -> Result<f32> {
    let pixels: u16 = text
        .parse()
        .ok()
        .with_context(|| format!("expected window pixels, not {text}"))?;
    Ok(pixels.into())
}

fn parse_button(name: &str) -> Result<PointerButton> {
    Ok(match name {
        "left" => PointerButton::Primary,
        "right" => PointerButton::Secondary,
        "middle" => PointerButton::Middle,
        _ => bail!("expected left, right or middle, not {name}"),
    })
}

fn parse_key(name: &str, pressed: bool) -> Result<Action> {
    let modifier = match name {
        "shift" => Modifiers::SHIFT,
        // On Windows egui expects both names of the key.
        "ctrl" => Modifiers::CTRL | Modifiers::COMMAND,
        "alt" => Modifiers::ALT,
        _ => {
            let key = Key::from_name(name).with_context(|| format!("unknown key {name}"))?;
            return Ok(Action::Key(key, pressed));
        }
    };
    Ok(Action::Modifier(modifier, pressed))
}

/// What the window itself must do for the script.
#[derive(Debug, PartialEq)]
pub(super) enum Order {
    Picture(PathBuf),
    CloseButton,
    Close,
    /// The session ends with this error.
    Fail(String),
}

/// What the last finished step says about the game.
#[derive(Clone, Copy, Default)]
pub(super) struct Progress {
    pub(super) ticks: i64,
    /// See [`super::WindowDriver::play_obstacle`]. `None` when nobody asked.
    pub(super) obstacle: Option<i64>,
}

impl Progress {
    fn plays_since(self, ticks: i64) -> bool {
        self.obstacle == Some(0) && self.ticks > ticks
    }

    fn reason(self) -> &'static str {
        match self.obstacle {
            Some(0) => "the game clock stands still (paused?)",
            Some(1) => "a loading screen is shown",
            Some(2) => "no household is active",
            _ => "the game did not say whether it runs",
        }
    }
}

/// Plays a script into the raw events of the window's frames.
pub(super) struct Player {
    folder: PathBuf,
    steps: std::iter::Peekable<std::vec::IntoIter<Step>>,
    /// When the previous action was given, on the caller's clock.
    last: Option<Duration>,
    /// When a `play` line was reached, and the game's ticks at that moment.
    waits: Option<(Duration, i64)>,
    position: [f32; 2],
    modifiers: Modifiers,
}

impl Player {
    pub(super) fn new(input: LiveInput) -> Self {
        Self {
            folder: input.folder,
            steps: input.steps.into_iter().peekable(),
            last: None,
            waits: None,
            position: [0.; 2],
            modifiers: Modifiers::NONE,
        }
    }

    /// Whether the script stands at a `play` line.
    pub(super) fn waits(&self) -> bool {
        self.waits.is_some()
    }

    /// Replaces the user's events by those due at `now`. The delays start with
    /// the first call. After the last action the window hears the user again.
    pub(super) fn feed(
        &mut self,
        now: Duration,
        game: Progress,
        pixels_per_point: f32,
        raw: &mut egui::RawInput,
    ) -> Vec<Order> {
        let mut orders = Vec::new();
        if self.steps.peek().is_none() && self.waits.is_none() {
            return orders;
        }
        raw.events.clear();
        // Another window may have the keyboard of the user meanwhile.
        raw.focused = true;
        let mut last = *self.last.get_or_insert(now);
        if let Some((since, ticks)) = self.waits {
            if game.plays_since(ticks) {
                last = now;
            } else if now.saturating_sub(since) < PLAY_LIMIT {
                return orders;
            } else {
                self.steps = Vec::new().into_iter().peekable();
                orders.push(Order::Fail(format!(
                    "{VARIABLE}: play waited {} s in vain: {}",
                    PLAY_LIMIT.as_secs(),
                    game.reason()
                )));
            }
            self.waits = None;
        }
        while let Some(step) = self
            .steps
            .next_if(|step| now.saturating_sub(last) >= step.delay)
        {
            println!("BOOT_STAGE\t{VARIABLE}: {}", step.text);
            last = now;
            let pos = |[x, y]: [f32; 2]| egui::pos2(x / pixels_per_point, y / pixels_per_point);
            match step.action {
                Action::Move(position) => {
                    self.position = position;
                    raw.events.push(Event::PointerMoved(pos(position)));
                }
                Action::Button(button, pressed) => raw.events.push(Event::PointerButton {
                    pos: pos(self.position),
                    button,
                    pressed,
                    modifiers: self.modifiers,
                }),
                Action::Wheel(notches) => raw.events.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0., notches),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: self.modifiers,
                }),
                Action::Key(key, pressed) => raw.events.push(Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: self.modifiers,
                }),
                Action::Modifier(modifier, pressed) => {
                    self.modifiers = if pressed {
                        self.modifiers | modifier
                    } else {
                        without(self.modifiers, modifier)
                    };
                    raw.events.push(Event::ModifiersChanged(self.modifiers));
                }
                Action::Text(text) => raw.events.extend(
                    text.chars()
                        .map(|character| Event::Text(character.to_string())),
                ),
                Action::Picture(name) => {
                    orders.push(Order::Picture(self.folder.join(name + ".png")));
                }
                Action::Play => {
                    self.waits = Some((now, game.ticks));
                    break;
                }
                Action::CloseButton => orders.push(Order::CloseButton),
                Action::Close => orders.push(Order::Close),
            }
        }
        self.last = Some(last);
        orders
    }
}

fn without(held: Modifiers, released: Modifiers) -> Modifiers {
    Modifiers {
        alt: held.alt && !released.alt,
        ctrl: held.ctrl && !released.ctrl,
        shift: held.shift && !released.shift,
        mac_cmd: held.mac_cmd && !released.mac_cmd,
        command: held.command && !released.command,
    }
}

/// Saves the next painted frame of the window. An existing picture stays.
pub(super) fn save_picture(ctx: &egui::Context, path: PathBuf) {
    ctx.request_screenshot(move |image| {
        let outcome = write_picture(&path, &image);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match outcome {
            Ok(()) => println!("BOOT_STAGE\t{VARIABLE}: saved {name}"),
            Err(error) => println!("BOOT_STAGE\t{VARIABLE}: {name} is not saved: {error:#}"),
        }
    });
}

fn write_picture(path: &Path, image: &egui::ColorImage) -> Result<()> {
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
    let [width, height] = image.resolution();
    let pixels: Vec<u8> = image
        .pixels()
        .iter()
        .flat_map(|pixel| [pixel.r(), pixel.g(), pixel.b()])
        .collect();
    let file = std::io::BufWriter::new(std::fs::File::create_new(path)?);
    PngEncoder::new(file).write_image(
        &pixels,
        u32::try_from(width)?,
        u32::try_from(height)?,
        ExtendedColorType::Rgb8,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(text: &str) -> LiveInput {
        LiveInput {
            folder: "out".into(),
            steps: parse(text).unwrap(),
        }
    }

    fn feed(player: &mut Player, ms: u64, events: Vec<Event>) -> (Vec<Event>, Vec<Order>) {
        feed_in(player, ms, Progress::default(), events)
    }

    fn feed_in(
        player: &mut Player,
        ms: u64,
        game: Progress,
        events: Vec<Event>,
    ) -> (Vec<Event>, Vec<Order>) {
        let plays = player.steps.peek().is_some() || player.waits();
        let mut raw = egui::RawInput {
            events,
            focused: false,
            ..Default::default()
        };
        let orders = player.feed(Duration::from_millis(ms), game, 2., &mut raw);
        assert_eq!(raw.focused, plays);
        (raw.events, orders)
    }

    fn button(pressed: bool, modifiers: Modifiers) -> Event {
        Event::PointerButton {
            pos: egui::pos2(50., 100.),
            button: PointerButton::Primary,
            pressed,
            modifiers,
        }
    }

    #[test]
    fn a_script_replaces_the_events_of_the_window_until_it_ends() {
        let mut player = Player::new(script(
            "0 move 100 200 # over the lot\n\n100 press shift\n0 down left\n50 up left\n0 release shift",
        ));
        let moved = || Event::PointerMoved(egui::pos2(50., 100.));
        let foreign = || vec![Event::PointerGone, Event::WindowFocused(false)];
        // The clock of the script starts with its first frame.
        assert_eq!(feed(&mut player, 7000, foreign()).0, [moved()]);
        assert_eq!(feed(&mut player, 7099, foreign()).0, []);
        assert_eq!(
            feed(&mut player, 7110, foreign()).0,
            [
                Event::ModifiersChanged(Modifiers::SHIFT),
                button(true, Modifiers::SHIFT)
            ]
        );
        // A late frame moves the rest of the script instead of joining it.
        assert_eq!(feed(&mut player, 7155, vec![]).0, []);
        assert_eq!(
            feed(&mut player, 7160, vec![]).0,
            [
                button(false, Modifiers::SHIFT),
                Event::ModifiersChanged(Modifiers::NONE)
            ]
        );
        assert_eq!(feed(&mut player, 7170, foreign()).0, foreign());
    }

    #[test]
    fn pictures_and_the_end_are_orders_for_the_window() {
        let mut player = Player::new(script("0 picture c-01\n10 close"));
        let picture = Order::Picture(Path::new("out").join("c-01.png"));
        assert_eq!(feed(&mut player, 0, vec![]).1, [picture]);
        assert_eq!(feed(&mut player, 10, vec![]).1, [Order::Close]);
        let mut player = Player::new(script("0 close-button"));
        assert_eq!(feed(&mut player, 0, vec![]).1, [Order::CloseButton]);
    }

    fn game(ticks: i64, obstacle: impl Into<Option<i64>>) -> Progress {
        Progress {
            ticks,
            obstacle: obstacle.into(),
        }
    }

    #[test]
    fn play_waits_until_the_game_runs_and_the_next_pause_starts_there() {
        let mut player = Player::new(script("10 play\n100 close"));
        let foreign = || vec![Event::PointerGone];
        let mut wait = |ms, game, waits| {
            let (events, orders) = feed_in(&mut player, ms, game, foreign());
            assert_eq!(events, [], "the user is not heard at {ms}");
            assert_eq!(player.waits(), waits, "at {ms}");
            orders
        };
        assert_eq!(wait(0, game(40, 0), false), []);
        assert_eq!(wait(10, game(40, 0), true), []);
        for late in [game(41, None), game(42, 1), game(43, 2), game(40, 0)] {
            assert_eq!(wait(5000, late, true), []);
        }
        // The game may stand paused again when the script looks.
        assert_eq!(wait(9000, game(44, 0), false), []);
        assert_eq!(wait(9099, game(44, None), false), []);
        assert_eq!(wait(9100, game(44, None), false), [Order::Close]);
    }

    #[test]
    fn play_gives_up_after_its_limit_with_the_reason() {
        for (game, reason) in [
            (game(7, 0), "the game clock stands still"),
            (game(9, 1), "a loading screen is shown"),
            (game(9, 2), "no household is active"),
            (game(9, None), "the game did not say"),
        ] {
            // Also as the last line.
            for text in ["0 play", "0 play\n0 close"] {
                let mut player = Player::new(script(text));
                let start = Progress { ticks: 7, ..game };
                assert_eq!(feed_in(&mut player, 50, start, vec![]).1, []);
                assert_eq!(feed_in(&mut player, 300_049, game, vec![]).1, []);
                let orders = feed_in(&mut player, 300_050, game, vec![]).1;
                let [Order::Fail(error)] = &orders[..] else {
                    panic!("{orders:?}");
                };
                assert!(error.contains(reason), "{error}");
                assert_eq!(feed_in(&mut player, 300_060, game, vec![]).1, []);
            }
        }
        // A game that runs at the last moment still counts.
        let mut player = Player::new(script("0 play"));
        feed(&mut player, 0, vec![]);
        assert_eq!(feed_in(&mut player, 300_000, game(1, 0), vec![]).1, []);
        assert!(!player.waits());
    }

    #[test]
    fn play_takes_no_word() {
        assert_eq!(script("0 play").steps[0].action, Action::Play);
        let error = parse("0 close\n0 play now").unwrap_err();
        assert!(format!("{error:#}").starts_with("line 2: unknown action"));
    }

    #[test]
    fn enter_is_a_key() {
        assert_eq!(
            script("0 press Enter").steps[0].action,
            Action::Key(Key::Enter, true)
        );
    }

    #[test]
    fn keys_and_the_wheel_have_the_form_of_real_ones() {
        let mut player = Player::new(script(
            "0 move 0 0\n0 wheel -2\n0 press ctrl\n0 press Z\n0 release Z",
        ));
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let key = |pressed| Event::Key {
            key: Key::Z,
            physical_key: Some(Key::Z),
            pressed,
            repeat: false,
            modifiers: ctrl,
        };
        assert_eq!(
            feed(&mut player, 0, vec![]).0[1..],
            [
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0., -2.),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: Modifiers::NONE,
                },
                Event::ModifiersChanged(ctrl),
                key(true),
                key(false)
            ]
        );
    }

    #[test]
    fn text_is_typed_one_character_after_the_other() {
        let mut player = Player::new(script("0 text Ян Ли  # a name"));
        let typed = ["Я", "н", " ", "Л", "и"].map(|text| Event::Text(text.into()));
        assert_eq!(feed(&mut player, 0, vec![]).0, typed);
    }

    #[test]
    fn a_script_with_a_mistake_is_refused_with_its_line() {
        for (text, line) in [
            ("0 move 1", 1),
            ("0 move 1 2\nsoon close", 2),
            ("600001 close", 1),
            ("0 move -1 5", 1),
            ("0 down left", 1),
            ("0 wheel 1", 1),
            ("0 move 1 1\n0 wheel 0", 2),
            ("0 move 1 1\n\n0 down thumb", 3),
            ("0 press Hyper", 1),
            ("0 picture ../a", 1),
            ("0 type hello", 1),
            ("0 text", 1),
        ] {
            let error = format!("{:#}", parse(text).unwrap_err());
            assert!(
                error.starts_with(&format!("line {line}: ")),
                "{text}: {error}"
            );
        }
        assert!(parse("# nothing\n\n").is_err());
    }

    #[test]
    fn a_file_is_needed_and_a_measurement_refuses_it() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("input.txt");
        for unset in [None, Some(OsStr::new(""))] {
            assert_eq!(requested(unset, true).unwrap(), (None, None));
        }
        for measured in [false, true] {
            let (input, warning) = requested(Some(path.as_os_str()), measured).unwrap();
            assert_eq!(input, None);
            assert!(warning.unwrap().contains(VARIABLE));
        }
        std::fs::write(&path, "5 close").unwrap();
        let (input, warning) = requested(Some(path.as_os_str()), false).unwrap();
        assert_eq!(input.unwrap().folder, folder.path());
        assert_eq!(warning, None);
        let error = requested(Some(path.as_os_str()), true).unwrap_err();
        assert!(error.to_string().contains(VARIABLE), "{error}");
    }

    #[test]
    fn a_picture_keeps_its_colours_and_never_replaces_another() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.png");
        let colours = [egui::Color32::RED, egui::Color32::BLUE];
        let shown = egui::ColorImage::new([2, 1], colours.to_vec());
        write_picture(&path, &shown).unwrap();
        let saved = image::open(&path).unwrap().to_rgb8();
        assert_eq!(saved.into_raw(), [255, 0, 0, 0, 0, 255]);
        assert!(write_picture(&path, &shown).is_err());
    }
}
