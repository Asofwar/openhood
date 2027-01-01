//! Lead a window from one game process to the next, see [`crate::session_chain`].

use anyhow::Result;

use super::{Surface, WindowDriver};
use crate::session_chain::{Next, Notes};

/// Scripts that can ask for another world.
pub(crate) trait Scripts: WindowDriver {
    /// What they asked for, once their steps have come to it.
    fn wanted(&mut self) -> Result<Option<Next>>;

    /// What they asked for did not open, and nothing replaces their window.
    fn refused(&mut self) -> Result<()>;
}

/// Runs the steps of a window until another window replaces it.
pub(crate) struct Linked<S> {
    scripts: S,
    notes: Notes,
    surface: Surface,
    steps: u32,
    /// The clock of the last frame with a scene.
    seconds: f32,
    /// Another process loads what the scripts asked for.
    waits: bool,
    /// The player closed the window meanwhile.
    closed: bool,
}

impl<S: Scripts> Linked<S> {
    pub(super) fn new(scripts: S, notes: Notes, surface: Surface) -> Self {
        Self {
            scripts,
            notes,
            surface,
            steps: 0,
            seconds: 0.,
            waits: false,
            closed: false,
        }
    }

    /// Ends the link of a closed window. Unless another window has replaced it,
    /// nobody waits any more for what the scripts asked for.
    pub(crate) fn closed(self) -> Result<()> {
        if self.waits && !self.notes.is_released() {
            self.notes.take_back()?;
        }
        Ok(())
    }

    /// Gives a step without a scene its frame. A main menu has only the game's
    /// interface. A world that the game has left keeps its last picture.
    fn complete_frame(&mut self) {
        let mut viewport = self.surface.lock();
        if self.surface.lot == 0 {
            viewport.scene_hidden = true;
        } else if !self.waits {
            self.seconds = viewport.completed_seconds.unwrap_or(self.seconds);
            return;
        }
        viewport.completed_seconds.get_or_insert(self.seconds);
    }
}

impl<S: Scripts> WindowDriver for Linked<S> {
    fn advance(&mut self, speed: i32) -> Result<i64> {
        self.steps = self.steps.saturating_add(1);
        if self.steps == 2 {
            // The window starts a step after it has drawn the one before.
            self.notes.mark_shown()?;
        }
        if self.waits && !self.closed && self.notes.take_refusal()? {
            println!("BOOT_STAGE\tthe game hears that its world did not open");
            self.waits = false;
            self.scripts.refused()?;
        }
        let ticks = self.scripts.advance(speed)?;
        if !self.waits {
            if let Some(next) = self.scripts.wanted()? {
                println!("BOOT_STAGE\tthe game asks for {next:?}, this window waits for it");
                self.notes.ask(&next)?;
                self.waits = true;
            }
        }
        self.complete_frame();
        Ok(ticks)
    }

    fn current_speed(&mut self) -> Result<i32> {
        self.scripts.current_speed()
    }

    fn show_played_sim(&mut self) -> Result<()> {
        self.scripts.show_played_sim()
    }

    fn ask_to_quit(&mut self) -> Result<()> {
        if !self.waits {
            return self.scripts.ask_to_quit();
        }
        // Everything is saved, and the scripts answer nobody any more.
        self.notes.take_back()?;
        self.closed = true;
        Ok(())
    }

    fn ended(&mut self) -> Result<bool> {
        if self.waits {
            return Ok(self.closed || self.notes.is_released());
        }
        self.scripts.ended()
    }

    fn play_obstacle(&mut self) -> Result<i64> {
        self.scripts.play_obstacle()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "system" fn no_display(_: u32, _: u32, _: u32, _: u8) {}

    /// Leaves a world, or opens one from the menu, with the third step.
    struct Played {
        steps: i64,
        next: Option<Next>,
        surface: Surface,
        asked: u32,
        refusals: u32,
    }

    impl WindowDriver for Played {
        fn advance(&mut self, _: i32) -> Result<i64> {
            self.steps += 1;
            let mut viewport = self.surface.lock();
            viewport.completed_seconds =
                (self.surface.lot != 0 && self.steps < 3).then_some(600. + self.steps as f32);
            Ok(self.steps)
        }

        fn current_speed(&mut self) -> Result<i32> {
            Ok(1)
        }

        fn show_played_sim(&mut self) -> Result<()> {
            Ok(())
        }

        fn ask_to_quit(&mut self) -> Result<()> {
            self.asked += 1;
            Ok(())
        }

        fn ended(&mut self) -> Result<bool> {
            Ok(self.steps >= 3 && self.surface.lot != 0)
        }

        fn play_obstacle(&mut self) -> Result<i64> {
            Ok(self.steps)
        }
    }

    impl Scripts for Played {
        fn wanted(&mut self) -> Result<Option<Next>> {
            Ok(self
                .next
                .clone()
                .filter(|_| self.steps >= 3 && self.refusals == 0))
        }

        fn refused(&mut self) -> Result<()> {
            self.refusals += 1;
            Ok(())
        }
    }

    fn linked(lot: u64, next: Option<Next>) -> Result<(Linked<Played>, tempfile::TempDir)> {
        let folder = tempfile::tempdir()?;
        let surface = Surface::new(lot, no_display);
        let scripts = Played {
            steps: 0,
            next,
            surface: surface.clone(),
            asked: 0,
            refusals: 0,
        };
        let notes = Notes::in_folder(folder.path());
        Ok((Linked::new(scripts, notes, surface), folder))
    }

    #[test]
    fn a_game_on_its_way_to_the_menu_keeps_its_last_picture_until_the_menu_shows() -> Result<()> {
        let (mut game, folder) = linked(7, Some(Next::Menu))?;
        for step in 1..=5 {
            assert_eq!(game.advance(-1)?, step);
            assert!(!game.ended()?, "step {step}");
            let viewport = game.surface.lock();
            assert_eq!(
                viewport.completed_seconds,
                Some(600. + step.min(2) as f32),
                "each step has a frame"
            );
            assert!(!viewport.scene_hidden);
        }
        let note = std::fs::read_to_string(folder.path().join("next.json"))?;
        assert_eq!(note, "\"Menu\"");
        std::fs::write(folder.path().join("leave"), [])?;
        assert!(game.ended()?);
        Ok(())
    }

    #[test]
    fn the_script_hears_what_keeps_the_game_from_being_played() -> Result<()> {
        let (mut game, _folder) = linked(7, None)?;
        game.advance(-1)?;
        // As the window calls it, through a reference.
        let mut driver = &mut game;
        assert_eq!(WindowDriver::play_obstacle(&mut driver)?, 1);
        Ok(())
    }

    #[test]
    fn a_menu_shows_the_interface_alone_and_waits_for_the_town() -> Result<()> {
        let town = Next::World("Sunset Valley.world".into());
        let (mut menu, folder) = linked(0, Some(town))?;
        for step in 1..=3 {
            menu.advance(-1)?;
            let viewport = menu.surface.lock();
            assert!(viewport.scene_hidden && viewport.completed_seconds == Some(0.));
            // The first drawn frame is known only with the next step.
            assert_eq!(folder.path().join("shown").exists(), step > 1);
            assert_eq!(folder.path().join("next.json").exists(), step > 2);
        }
        assert!(!menu.ended()?);
        Ok(())
    }

    #[test]
    fn a_player_who_closes_a_waiting_window_takes_the_request_back() -> Result<()> {
        let (mut game, folder) = linked(7, Some(Next::Menu))?;
        game.advance(-1)?;
        game.ask_to_quit()?;
        assert_eq!(game.scripts.asked, 1, "a running game asks its player");
        game.advance(-1)?;
        game.advance(-1)?;
        game.ask_to_quit()?;
        assert_eq!(game.scripts.asked, 1);
        assert!(game.ended()? && !folder.path().join("next.json").exists());
        Ok(())
    }

    #[test]
    fn a_menu_goes_on_with_its_player_after_a_save_that_does_not_open() -> Result<()> {
        let save = Next::Save("store/version-3/data.sims3".into(), "Family.sims3".into());
        let (mut menu, folder) = linked(0, Some(save))?;
        for _ in 0..3 {
            menu.advance(-1)?;
        }
        std::fs::remove_file(folder.path().join("next.json"))?;
        std::fs::write(folder.path().join("refused"), [])?;
        for _ in 0..2 {
            menu.advance(-1)?;
            assert_eq!(menu.scripts.refusals, 1, "the scripts hear of it once");
        }
        assert!(!menu.ended()?);
        // The close button reaches the scripts again.
        menu.ask_to_quit()?;
        assert_eq!(menu.scripts.asked, 1);
        Ok(())
    }

    /// The `close` of an input script, and a window without a player.
    #[test]
    fn a_window_that_closes_without_a_question_takes_the_request_back() -> Result<()> {
        for replaced in [false, true] {
            let (mut game, folder) = linked(7, Some(Next::Menu))?;
            for _ in 0..3 {
                game.advance(-1)?;
            }
            let note = folder.path().join("next.json");
            assert!(note.exists());
            if replaced {
                std::fs::write(folder.path().join("leave"), [])?;
            }
            game.closed()?;
            assert_eq!(note.exists(), replaced);
        }
        Ok(())
    }

    #[test]
    fn a_game_that_quits_asks_for_nothing() -> Result<()> {
        let (mut game, folder) = linked(7, None)?;
        for _ in 0..3 {
            game.advance(-1)?;
        }
        assert!(game.ended()? && !folder.path().join("next.json").exists());
        Ok(())
    }
}
