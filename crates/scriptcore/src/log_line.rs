//! Lines for the log of the game.

use std::fmt::{Arguments, Display, Formatter, Result};

/// A line that reaches the log in one piece.
///
/// The error stream has no buffer: every piece of a format is a write of its
/// own. In a session whose log goes straight to the disk a clip event with
/// its nine pieces took half a millisecond, and a crowd of them held a step
/// for a third of a second.
pub(crate) struct Line<'a>(pub(crate) Arguments<'a>);

impl Display for Line<'_> {
    fn fmt(&self, to: &mut Formatter<'_>) -> Result {
        to.write_str(&format!("{}\n", self.0))
    }
}

/// Replaces the macro of the standard library in this crate. It goes through
/// `eprint` so that a test still captures its lines.
macro_rules! eprintln {
    ($($arg:tt)*) => {
        ::std::eprint!("{}", $crate::log_line::Line(::std::format_args!($($arg)*)))
    };
}

#[cfg(test)]
mod tests {
    use super::Line;
    use std::fmt::{self, Write};

    #[derive(Default)]
    struct Pieces(Vec<String>);

    impl Write for Pieces {
        fn write_str(&mut self, piece: &str) -> fmt::Result {
            self.0.push(piece.to_owned());
            Ok(())
        }
    }

    #[test]
    fn a_line_with_a_quoted_name_is_written_once() {
        let (object, name) = (0x2B99_u64, "foot_step");
        let mut pieces = Pieces::default();
        write!(
            pieces,
            "{}",
            Line(format_args!("SOUND object={object:016X} name={name:?}"))
        )
        .unwrap();
        assert_eq!(
            pieces.0,
            ["SOUND object=0000000000002B99 name=\"foot_step\"\n"]
        );
    }
}
