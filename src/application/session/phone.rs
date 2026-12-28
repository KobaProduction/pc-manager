//! One temporary user-authorized desktop session. No persistent access.
use domain::controls::Percent;
use std::io;

pub enum Audio {
    Read,
    SetVolume(Percent),
    SetMuted(bool),
}

pub enum Action {
    Move(i16, i16),
    Scroll(i16),
    Primary,
    Secondary,
    MiddleClick,
    PreviousTrack,
    PlayPause,
    NextTrack,
    Audio(Audio),
    PreviousSlide,
    NextSlide,
    StartSlides,
    EndSlides,
    Sleep,
    Shutdown,

    Type(String),
    Enter,
    Backspace,
    Frame,
    Tap(u16, u16),
    Check,
}

/// Packed RGB8 pixels in row-major order, without row padding.
pub struct Frame {
    pub rgb: Vec<u8>,
    pub size: (usize, usize),
}

pub enum Output {
    Applied,
    Volume(Option<(Percent, bool)>),
    Frame(Frame),
    Denied,
}

pub trait Desktop {
    /// # Errors
    /// Fails closed for a locked or inaccessible desktop.
    fn ensure_interactive(&self) -> io::Result<()>;
    /// # Errors
    /// Reports input refused by the OS.
    fn input(&self, action: Action) -> io::Result<()>;
    fn audio(&self, action: Audio) -> Option<(Percent, bool)>;
    /// # Errors
    /// Reports screen read failure.
    fn frame(&self) -> io::Result<Frame>;
}

/// # Errors
/// A desktop transition or OS failure invalidates the session.
pub fn execute(desktop: &impl Desktop, screen: bool, action: Action) -> io::Result<Output> {
    desktop.ensure_interactive()?;
    match action {
        Action::Frame | Action::Tap(..) if !screen => Ok(Output::Denied),
        Action::Frame => {
            let frame = desktop.frame()?;
            desktop.ensure_interactive()?;
            Ok(Output::Frame(frame))
        }
        Action::Audio(action) => Ok(Output::Volume(desktop.audio(action))),
        Action::Check => Ok(Output::Applied),
        action => desktop.input(action).map(|()| Output::Applied),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fake(Cell<bool>);
    impl Desktop for Fake {
        fn ensure_interactive(&self) -> io::Result<()> {
            if self.0.get() {
                Ok(())
            } else {
                Err(io::Error::other("locked"))
            }
        }
        fn input(&self, _: Action) -> io::Result<()> {
            panic!("unexpected input")
        }
        fn audio(&self, _: Audio) -> Option<(Percent, bool)> {
            panic!("unexpected audio command")
        }
        fn frame(&self) -> io::Result<Frame> {
            self.0.set(false);
            Ok(Frame {
                rgb: vec![0; 3],
                size: (1, 1),
            })
        }
    }
    #[test]
    fn permission_and_lock_transitions_fail_closed() {
        let desktop = Fake(Cell::new(true));
        assert!(matches!(
            execute(&desktop, false, Action::Frame),
            Ok(Output::Denied)
        ));
        assert!(matches!(
            execute(&desktop, false, Action::Tap(1, 2)),
            Ok(Output::Denied)
        ));
        assert!(execute(&desktop, true, Action::Frame).is_err());
        assert!(execute(&desktop, true, Action::Primary).is_err());
    }
}
