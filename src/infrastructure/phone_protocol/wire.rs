use super::{MAX_TEXT, invalid};
use std::io;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Move(i16, i16),
    Scroll(i16),
    Click,
    SecondaryClick,
    MiddleClick,
    PreviousTrack,
    PlayPause,
    NextTrack,
    ReadVolume,
    SetVolume(u8),
    SetMuted(bool),
    PreviousSlide,
    NextSlide,
    StartSlides,
    EndSlides,
    Sleep,
    Shutdown,

    Text(String),
    Enter,
    Backspace,
    Stream(bool),
    Monitor(u8),
    ViewTap(u32, u16, u16),
    Tap(u16, u16),
    Ping,
    Disconnect,
}
impl Command {
    #[must_use]
    pub fn allowed(&self, screen: bool) -> bool {
        match self {
            Self::SetVolume(n) => *n <= 100,
            Self::Text(text) => {
                !text.is_empty() && text.len() <= MAX_TEXT && !text.chars().any(char::is_control)
            }
            Self::Move(x, y) => x.unsigned_abs() <= 4096 && y.unsigned_abs() <= 4096,
            Self::Scroll(n) => (1..=12).contains(&n.unsigned_abs()),
            Self::Stream(true) | Self::Monitor(_) | Self::ViewTap(..) | Self::Tap(..) => screen,
            _ => true,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Sent,
    Denied,
    Pong,
    Volume(u8, bool),
    NoAudio,
    Permissions(super::Grants),
    Displays(u8, u8, u32),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Paired(super::Ticket),
    Confirm,
    Stored,
    Registered,
    Input(Command),
    Status(Reply),
}

// One complete binary SCTP message. All 16-bit integers are big endian.
impl Message {
    pub(super) fn encode(&self) -> Vec<u8> {
        match self {
            Self::Paired(ticket) => encode_ticket(ticket),
            Self::Confirm => vec![134],
            Self::Stored => vec![135],
            Self::Registered => vec![136],
            Self::Input(command) => encode_input(command),
            Self::Status(reply) => status(reply),
        }
    }

    pub(super) fn decode(bytes: &[u8]) -> io::Result<Self> {
        match *bytes {
            [17, n @ 0..=100] => Ok(Self::Input(Command::SetVolume(n))),
            [18, on @ 0..=1] => Ok(Self::Input(Command::SetMuted(on == 1))),
            [131, n @ 0..=100, on @ 0..=1] => Ok(Self::Status(Reply::Volume(n, on == 1))),
            [133, ref bytes @ ..] => decode_ticket(bytes),
            [134] => Ok(Self::Confirm),
            [135] => Ok(Self::Stored),
            [136] => Ok(Self::Registered),
            [132] => Ok(Self::Status(Reply::NoAudio)),
            _ => Self::session(bytes),
        }
    }

    fn session(bytes: &[u8]) -> io::Result<Self> {
        match *bytes {
            [25, index] => Ok(Self::Input(Command::Monitor(index))),
            [137, flags @ 0..=31] => Ok(Self::Status(Reply::Permissions(unpack(flags)))),
            [138, 0, 0] => Ok(Self::Status(Reply::Displays(0, 0, 0))),
            [138, index, count, a, b, c, d] if index < count => {
                let serial = serial([a, b, c, d])?;
                Ok(Self::Status(Reply::Displays(index, count, serial)))
            }
            [26, a, b, c, d, x_high, x_low, y_high, y_low] => Ok(Self::Input(Command::ViewTap(
                serial([a, b, c, d])?,
                u16::from_be_bytes([x_high, x_low]),
                u16::from_be_bytes([y_high, y_low]),
            ))),
            _ => Self::input(bytes),
        }
    }
    fn input(bytes: &[u8]) -> io::Result<Self> {
        let cmd = match *bytes {
            [1, a, b, c, d] => {
                Command::Move(i16::from_be_bytes([a, b]), i16::from_be_bytes([c, d]))
            }
            [2, a, b] => Command::Scroll(i16::from_be_bytes([a, b])),
            [3, a, b, c, d] => Command::Tap(u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])),
            [4, ref data @ ..] if data.len() <= MAX_TEXT => {
                Command::Text(std::str::from_utf8(data).map_err(invalid)?.to_owned())
            }
            [5, on @ 0..=1] => Command::Stream(on == 1),
            [op] => return single(op),
            _ => return Err(invalid("input")),
        };
        Ok(Self::Input(cmd))
    }
}
fn control(command: &Command) -> Vec<u8> {
    match command {
        Command::SetVolume(n) => vec![17, *n],
        Command::SetMuted(on) => vec![18, u8::from(*on)],
        _ => vec![button(command)],
    }
}

fn encode_input(command: &Command) -> Vec<u8> {
    match command {
        Command::Move(x, y) => pair(1, x.to_be_bytes(), y.to_be_bytes()),
        Command::Scroll(n) => [&[2][..], &n.to_be_bytes()].concat(),
        Command::Tap(x, y) => pair(3, x.to_be_bytes(), y.to_be_bytes()),
        Command::Text(s) => [&[4][..], s.as_bytes()].concat(),
        Command::Stream(on) => vec![5, u8::from(*on)],
        Command::Monitor(index) => vec![25, *index],
        Command::ViewTap(id, x, y) => [
            &[26][..],
            &id.to_be_bytes(),
            &x.to_be_bytes(),
            &y.to_be_bytes(),
        ]
        .concat(),
        _ => control(command),
    }
}
fn encode_ticket(ticket: &super::Ticket) -> Vec<u8> {
    let mut bytes = vec![133];
    serde_json::to_writer(&mut bytes, ticket).expect("serializing string fields");
    bytes
}

fn decode_ticket(bytes: &[u8]) -> io::Result<Message> {
    let ticket: super::Ticket = serde_json::from_slice(bytes).map_err(invalid)?;
    if !ticket.valid() {
        return Err(invalid("ticket"));
    }
    Ok(Message::Paired(ticket))
}

fn status(reply: &Reply) -> Vec<u8> {
    match reply {
        Reply::Sent => vec![128],
        Reply::Denied => vec![129],
        Reply::Pong => vec![130],
        Reply::Volume(n, on) => vec![131, *n, u8::from(*on)],
        Reply::NoAudio => vec![132],
        Reply::Permissions(grants) => vec![137, pack(*grants)],
        Reply::Displays(_, 0, _) => vec![138, 0, 0],
        Reply::Displays(index, count, id) => {
            [&[138, *index, *count][..], &id.to_be_bytes()].concat()
        }
    }
}
fn serial(bytes: [u8; 4]) -> io::Result<u32> {
    let id = u32::from_be_bytes(bytes);
    if id == 0 {
        return Err(invalid("screen serial"));
    }
    Ok(id)
}
fn pack(grants: super::Grants) -> u8 {
    let c = grants.controls;
    u8::from(grants.screen)
        | (u8::from(grants.power) << 1)
        | (u8::from(c.input) << 2)
        | (u8::from(c.media) << 3)
        | (u8::from(c.slides) << 4)
}
fn unpack(flags: u8) -> super::Grants {
    super::Grants {
        screen: flags & 1 != 0,
        power: flags & 2 != 0,
        controls: super::Controls {
            input: flags & 4 != 0,
            media: flags & 8 != 0,
            slides: flags & 16 != 0,
        },
    }
}
fn pair(op: u8, a: [u8; 2], b: [u8; 2]) -> Vec<u8> {
    vec![op, a[0], a[1], b[0], b[1]]
}
const BUTTONS: &[(u8, Command)] = &[
    (6, Command::Click),
    (7, Command::SecondaryClick),
    (8, Command::Enter),
    (9, Command::Backspace),
    (10, Command::Ping),
    (11, Command::Disconnect),
    (12, Command::MiddleClick),
    (13, Command::PreviousTrack),
    (14, Command::PlayPause),
    (15, Command::NextTrack),
    (16, Command::ReadVolume),
    (19, Command::PreviousSlide),
    (20, Command::NextSlide),
    (21, Command::StartSlides),
    (22, Command::EndSlides),
    (23, Command::Sleep),
    (24, Command::Shutdown),
];
fn button(cmd: &Command) -> u8 {
    BUTTONS
        .iter()
        .find(|(_, key)| key == cmd)
        .expect("payload handled separately")
        .0
}
fn single(op: u8) -> io::Result<Message> {
    let reply = match op {
        128 => Reply::Sent,
        129 => Reply::Denied,
        130 => Reply::Pong,
        _ => {
            return BUTTONS
                .iter()
                .find(|(code, _)| *code == op)
                .map(|(_, key)| Message::Input(key.clone()))
                .ok_or_else(|| invalid("opcode"));
        }
    };
    Ok(Message::Status(reply))
}

#[cfg(test)]
mod tests {
    #[test]
    fn live_access_and_display_selection_use_bounded_records() {
        for flags in 0..32 {
            let frame = Message::decode(&[137, flags]).unwrap();
            assert_eq!(frame.encode(), [137, flags]);
        }
        for bytes in [
            &[25, 2][..],
            &[138, 2, 3, 0, 0, 0, 7],
            &[26, 0, 0, 0, 1, 1, 2, 3, 4],
            &[138, 0, 0],
        ] {
            assert_eq!(Message::decode(bytes).unwrap().encode(), bytes);
        }
    }
    #[test]
    fn malformed_live_updates_are_rejected() {
        for bytes in [
            &[137, 32][..],
            &[138, 2, 2, 0, 0, 0, 7],
            &[138, 0, 1, 0, 0, 0, 0],
            &[138, 1, 0],
            &[25],
        ] {
            assert!(Message::decode(bytes).is_err());
        }
    }
    use super::*;
    #[test]
    fn control_opcodes_roundtrip() {
        for (code, cmd) in BUTTONS {
            let input = Message::Input(cmd.clone());
            assert_eq!(input.encode(), [*code]);
            assert_eq!(Message::decode(&[*code]).unwrap(), input);
        }
        assert_eq!(button(&Command::MiddleClick), 12);
        assert_eq!(button(&Command::Sleep), 23);
        assert_eq!(button(&Command::Shutdown), 24);
    }
    #[test]
    fn fixed_vectors() {
        assert_eq!(Message::Confirm.encode(), [134]);
        assert_eq!(Message::decode(&[134]).unwrap(), Message::Confirm);
        assert!(Message::decode(&[134, 1]).is_err());
        for message in [Message::Stored, Message::Registered] {
            assert_eq!(Message::decode(&message.encode()).unwrap(), message);
        }
        for (cmd, bytes) in [
            (Command::Move(-1, 37), vec![1, 255, 255, 0, 37]),
            (Command::Stream(true), vec![5, 1]),
            (Command::Text("Я".into()), vec![4, 208, 175]),
            (Command::Tap(256, 4095), vec![3, 1, 0, 15, 255]),
        ] {
            let input = Message::Input(cmd);
            assert_eq!(input.encode(), bytes);
            assert_eq!(Message::decode(&bytes).unwrap(), input);
        }
    }
    #[test]
    fn volume_bounds_and_mute_are_independent() {
        for n in [0, 57, 100] {
            let reply = Message::Status(Reply::Volume(n, true));
            assert_eq!(Message::decode(&[131, n, 1]).unwrap(), reply);
            assert_eq!(reply.encode(), [131, n, 1]);
            assert_eq!(
                Message::decode(&[17, n]).unwrap(),
                Message::Input(Command::SetVolume(n))
            );
        }
        for bytes in [&[17, 101][..], &[18, 2], &[131, 101, 0], &[131, 50, 2]] {
            assert!(Message::decode(bytes).is_err());
        }
    }
    #[test]
    fn invalid_messages() {
        for bytes in [
            &[][..],
            &[5, 2],
            &[4, 255],
            &[1, 0, 0],
            &[7, 0],
            &[25],
            &[23, 0],
        ] {
            assert!(Message::decode(bytes).is_err());
        }
    }
}
