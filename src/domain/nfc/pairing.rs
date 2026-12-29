//! Build a local Android launch record. Import never programs the tag.
use super::{Draft, Snapshot, Status, WriteRequest};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Initialize,
    ReplaceXiaomi,
    Prepend,
    MoveFirst,
}

pub enum Setup {
    Ready,
    Pending(Change, WriteRequest),
}

impl Setup {
    /// # Errors
    /// Rejects unreadable, malformed, protected or undersized tags.
    pub fn prepare(state: &Snapshot, nonce: &[u8; 32]) -> Result<Self, Status> {
        let mut draft = Draft::from_snapshot(state)?;
        let Some(change) = Change::required(draft.records()) else {
            return Ok(Self::Ready);
        };
        if change == Change::ReplaceXiaomi {
            draft.remove(0)?;
        }
        draft.enable_phone(nonce)?;
        Ok(Self::Pending(change, draft.prepare(state)?))
    }
}

impl Change {
    fn required(records: &[super::ndef::Record]) -> Option<Self> {
        match records
            .iter()
            .position(|record| record.phone_token().is_some())
        {
            Some(0) => None,
            Some(_) => Some(Self::MoveFirst),
            None => Some(match records {
                [] => Self::Initialize,
                [only] if only.is_xiaomi_connection() => Self::ReplaceXiaomi,
                _ => Self::Prepend,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nfc::ndef::{Record, decode, encode};

    fn snapshot(records: &[Record]) -> Snapshot {
        Snapshot {
            status: Status::Ready,
            present: true,
            field: Some(false),
            writable: true,
            max_content_size: 1020,
            content: encode(records).unwrap(),
            ..Snapshot::default()
        }
    }

    fn xiaomi() -> Record {
        Record {
            tnf: 4,
            kind: b"com.xiaomi.mi_connect_service:externaltype".to_vec(),
            id: vec![],
            payload: vec![1, 2, 3],
        }
    }

    #[test]
    fn default_import_installs_one_android_record_once() {
        for (mut state, expected) in [
            (snapshot(&[]), Change::Initialize),
            (snapshot(&[xiaomi()]), Change::ReplaceXiaomi),
        ] {
            let Setup::Pending(change, request) = Setup::prepare(&state, &[1; 32]).unwrap() else {
                panic!("expected a new pairing record");
            };
            assert!(change == expected);
            request.validate(&state).unwrap();
            state.content = request.content;
            assert_eq!(decode(&state.content).unwrap(), [Record::phone(&[1; 32])]);
            assert!(matches!(Setup::prepare(&state, &[2; 32]), Ok(Setup::Ready)));
            assert_eq!(state.phone_token(), Some([1; 32]));
        }
    }

    #[test]
    fn custom_contents_and_existing_token_survive_import() {
        let text = Record::text("Keep", "en").unwrap();
        let mut state = snapshot(&[text.clone(), xiaomi()]);
        let Ok(Setup::Pending(Change::Prepend, first)) = Setup::prepare(&state, &[2; 32]) else {
            panic!("expected non-destructive import");
        };
        let token = Record::phone(&[2; 32]);
        assert_eq!(
            decode(&first.content).unwrap(),
            [token.clone(), text.clone(), xiaomi()]
        );
        state.content = encode(&[text, xiaomi(), token]).unwrap();
        let Ok(Setup::Pending(Change::MoveFirst, next)) = Setup::prepare(&state, &[3; 32]) else {
            panic!("expected reordering");
        };
        assert_eq!(next.content, first.content);
    }

    #[test]
    fn import_is_bound_to_the_initial_message_and_requires_an_idle_field() {
        let mut state = snapshot(&[xiaomi()]);
        let Ok(Setup::Pending(_, request)) = Setup::prepare(&state, &[3; 32]) else {
            panic!("expected pending request");
        };
        state.field = Some(true);
        assert_eq!(request.validate(&state), Err(Status::Busy));
        state.field = Some(false);
        state.content.clear();
        assert_eq!(request.validate(&state), Err(Status::Conflict));
    }

    #[test]
    fn protected_invalid_and_undersized_tags_cannot_be_programmed() {
        let mut state = snapshot(&[]);
        state.max_content_size = 12;
        assert!(matches!(
            Setup::prepare(&state, &[3; 32]),
            Err(Status::InvalidData)
        ));
        state.writable = false;
        state.max_content_size = 1020;
        assert!(matches!(
            Setup::prepare(&state, &[3; 32]),
            Err(Status::ReadOnly)
        ));
        state.content = vec![0xff];
        assert!(matches!(
            Setup::prepare(&state, &[3; 32]),
            Err(Status::InvalidData)
        ));
    }
}
