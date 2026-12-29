//! Authorization policy for pairing and controlling a desktop.
use self::Action::{
    Backspace, EndSlides, Enter, MiddleClick, Move, NextSlide, NextTrack, PlayPause, PreviousSlide,
    PreviousTrack, Primary, Scroll, Secondary, StartSlides, Type,
};
use domain::controls::Percent;
use std::io;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PairingMode {
    Nearby,
    Code,
    Password,
}

impl PairingMode {
    #[must_use]
    pub fn requires_approval(self) -> bool {
        self == Self::Nearby
    }
    #[must_use]
    pub fn window(self) -> std::time::Duration {
        match self {
            Self::Code => std::time::Duration::from_mins(2),
            Self::Nearby | Self::Password => std::time::Duration::from_hours(1),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Controls {
    pub input: bool,
    pub media: bool,
    pub slides: bool,
}

#[derive(Clone, Copy, Default)]
pub struct Permissions {
    pub controls: Controls,
    pub power: bool,
    pub screen: bool,
}

impl Permissions {
    #[must_use]
    pub fn allows(self, action: &Action) -> bool {
        match action {
            Action::Check => true,
            Action::Frame(_) => self.screen,
            Action::Tap(..) => self.screen && self.controls.input,
            PreviousTrack | PlayPause | NextTrack | Action::Audio(_) => self.controls.media,
            PreviousSlide | NextSlide | StartSlides | EndSlides => self.controls.slides,
            Action::Sleep | Action::Shutdown => self.power,
            Move(..) | Scroll(_) | Primary | Secondary | MiddleClick | Type(_) | Enter
            | Backspace => self.controls.input,
        }
    }
}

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
    Frame(Display),
    Tap(Display, u16, u16),
    Check,
}

/// Physical monitor bounds in the virtual desktop coordinate space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Display {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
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
    /// Reports display enumeration failure. The primary display is first.
    fn displays(&self) -> io::Result<Vec<Display>>;
    /// # Errors
    /// Reports screen read failure.
    fn frame(&self, display: Display) -> io::Result<Frame>;
}

/// # Errors
/// A desktop transition or OS failure invalidates the session.
pub fn execute(
    desktop: &impl Desktop,
    permissions: Permissions,
    action: Action,
) -> io::Result<Output> {
    if !permissions.allows(&action) {
        return Ok(Output::Denied);
    }
    desktop.ensure_interactive()?;
    match action {
        Action::Frame(display) => {
            let frame = desktop.frame(display)?;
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

    const DISPLAY: Display = Display {
        left: 0,
        top: 0,
        width: 128,
        height: 64,
    };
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
        fn displays(&self) -> io::Result<Vec<Display>> {
            Ok(vec![DISPLAY])
        }
        fn frame(&self, _: Display) -> io::Result<Frame> {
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
            execute(&desktop, Permissions::default(), Action::Frame(DISPLAY)),
            Ok(Output::Denied)
        ));
        assert!(matches!(
            execute(&desktop, Permissions::default(), Action::Tap(DISPLAY, 1, 2)),
            Ok(Output::Denied)
        ));
        let mut permissions = Permissions {
            screen: true,
            ..Permissions::default()
        };
        assert!(!permissions.allows(&Action::Tap(DISPLAY, 1, 2)));
        permissions.controls.input = true;
        assert!(execute(&desktop, permissions, Action::Frame(DISPLAY)).is_err());
        assert!(execute(&desktop, permissions, Action::Primary).is_err());
    }
}
