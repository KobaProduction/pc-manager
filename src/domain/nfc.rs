pub mod ndef;
pub mod pairing;
pub mod type5;

use ndef::{Record, decode, encode};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    Ready,
    Absent,
    #[default]
    Unavailable,
    Denied,
    Failed,
    TimedOut,
    Busy,
    Conflict,
    ReadOnly,
    InvalidData,
    UnknownOutcome,
    Incompatible,
    DriverMissing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub status: Status,
    pub present: bool,
    pub name: String,
    pub uid: String,
    pub field: Option<bool>,
    pub capacity: usize,
    pub max_content_size: usize,
    pub writable: bool,
    pub event_driven: bool,
    pub content: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteRequest {
    pub expected: Vec<u8>,
    pub content: Vec<u8>,
}

impl Snapshot {
    #[must_use]
    pub fn phone_token(&self) -> Option<[u8; 32]> {
        if self.status != Status::Ready {
            return None;
        }
        decode(&self.content).ok()?.first()?.phone_token().copied()
    }
}

impl WriteRequest {
    /// # Errors
    /// Returns the observed failure, a content conflict, invalid data, read-only status or a busy field.
    pub fn validate(&self, current: &Snapshot) -> Result<(), Status> {
        validate_content(&self.expected, &self.content, current)?;
        if current.field != Some(false) {
            return Err(Status::Busy);
        }
        Ok(())
    }
}

fn validate_content(expected: &[u8], content: &[u8], current: &Snapshot) -> Result<(), Status> {
    if current.status != Status::Ready {
        return Err(current.status);
    }
    if expected != current.content {
        return Err(Status::Conflict);
    }
    if content.len() > current.max_content_size || decode(content).is_err() {
        return Err(Status::InvalidData);
    }
    if !current.writable {
        return Err(Status::ReadOnly);
    }
    Ok(())
}

/// A complete message whose write expectation remains fixed until the editor closes.
pub struct Draft {
    expected: Vec<u8>,
    original: Vec<Record>,
    records: Vec<Record>,
}

impl Draft {
    /// # Errors
    /// Returns the observed status for a tag that is not ready, or invalid data for malformed NDEF.
    pub fn from_snapshot(current: &Snapshot) -> Result<Self, Status> {
        if current.status != Status::Ready {
            return Err(current.status);
        }
        let records = decode(&current.content)?;
        Ok(Self {
            expected: current.content.clone(),
            original: records.clone(),
            records,
        })
    }

    #[must_use]
    pub fn records(&self) -> &[Record] {
        &self.records
    }

    #[must_use]
    pub fn dirty(&self) -> bool {
        self.records != self.original
    }

    #[must_use]
    pub fn conflicts(&self, observed: &Snapshot) -> bool {
        self.expected != observed.content
    }

    /// # Errors
    /// Returns invalid data if the edited message exceeds NDEF bounds or contains an invalid record.
    pub fn bytes(&self) -> Result<Vec<u8>, Status> {
        if self.dirty() {
            encode(&self.records)
        } else {
            Ok(self.expected.clone())
        }
    }

    /// # Errors
    /// Returns invalid data if the resulting message cannot be encoded.
    pub fn enable_phone(&mut self, nonce: &[u8; 32]) -> Result<(), Status> {
        if let Some(index) = self.records.iter().position(|r| r.phone_token().is_some()) {
            return self.move_record(index, 0);
        }
        self.insert(0, Record::phone(nonce))
    }

    /// # Errors
    /// Returns invalid data if the resulting message cannot be encoded.
    pub fn add(&mut self, record: Record) -> Result<(), Status> {
        self.insert(self.records.len(), record)
    }

    /// # Errors
    /// Returns invalid data for a missing record or an invalid resulting message.
    pub fn replace(&mut self, index: usize, mut record: Record) -> Result<(), Status> {
        let original = self.records.get(index).ok_or(Status::InvalidData)?;
        record.id.clone_from(&original.id);
        let mut next = self.records.clone();
        next[index] = record;
        self.set_records(next)
    }

    /// # Errors
    /// Returns invalid data when the record index is out of bounds.
    pub fn remove(&mut self, index: usize) -> Result<(), Status> {
        self.records.get(index).ok_or(Status::InvalidData)?;
        self.records.remove(index);
        Ok(())
    }

    /// # Errors
    /// Returns invalid data when either index is outside the current list.
    pub fn move_record(&mut self, from: usize, to: usize) -> Result<(), Status> {
        self.records.get(from).ok_or(Status::InvalidData)?;
        self.records.get(to).ok_or(Status::InvalidData)?;
        let record = self.records.remove(from);
        self.records.insert(to, record);
        Ok(())
    }

    /// # Errors
    /// Returns invalid data for an unknown index or a message exceeding the encoding limits.
    pub fn duplicate(&mut self, index: usize) -> Result<(), Status> {
        let record = self.records.get(index).ok_or(Status::InvalidData)?.clone();
        self.insert(index + 1, record)
    }

    /// # Errors
    /// Returns invalid data for an oversized or malformed NDEF message.
    pub fn import(&mut self, bytes: &[u8]) -> Result<(), Status> {
        self.records = decode(bytes)?;
        Ok(())
    }

    /// # Errors
    /// Rejects unchanged or invalid data and stale, unavailable or read-only tags.
    pub fn prepare(&self, observed: &Snapshot) -> Result<WriteRequest, Status> {
        if !self.dirty() {
            return Err(Status::InvalidData);
        }
        let content = self.bytes()?;
        validate_content(&self.expected, &content, observed)?;
        Ok(WriteRequest {
            expected: self.expected.clone(),
            content,
        })
    }

    fn insert(&mut self, index: usize, record: Record) -> Result<(), Status> {
        let mut next = self.records.clone();
        next.insert(index, record);
        self.set_records(next)
    }

    fn set_records(&mut self, next: Vec<Record>) -> Result<(), Status> {
        encode(&next)?;
        self.records = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ndef::Value;

    fn tag_with_vendor_record() -> (Snapshot, Record) {
        let factory = Record {
            tnf: 4,
            kind: b"xiaomi.example:test".to_vec(),
            id: vec![9],
            payload: vec![0, 3, 5],
        };
        let snapshot = Snapshot {
            status: Status::Ready,
            max_content_size: 1020,
            writable: true,
            field: Some(false),
            content: encode(std::slice::from_ref(&factory)).unwrap(),
            ..Default::default()
        };
        (snapshot, factory)
    }
    #[test]
    fn phone_tag_launches_first_without_losing_vendor_data_or_changing_an_existing_token() {
        let (snapshot, factory) = tag_with_vendor_record();
        let mut draft = Draft::from_snapshot(&snapshot).unwrap();
        draft.enable_phone(&[3; 32]).unwrap();
        draft.enable_phone(&[4; 32]).unwrap();
        let request = draft.prepare(&snapshot).unwrap();
        let records = decode(&request.content).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].phone_token(), Some(&[3; 32]));
        assert_eq!(records[0].kind, b"application/vnd.kobaproduction.pcmanager");
        assert_eq!(records[1], factory);
    }
    #[test]
    fn editing_text_preserves_opaque_records_and_refuses_a_stale_or_busy_tag() {
        let (mut snapshot, factory) = tag_with_vendor_record();
        let mut draft = Draft::from_snapshot(&snapshot).unwrap();
        draft.add(Record::text("Привет", "ru").unwrap()).unwrap();
        draft
            .add(Record::uri("https://example.org").unwrap())
            .unwrap();
        let request = draft.prepare(&snapshot).unwrap();
        let records = decode(&request.content).unwrap();
        assert_eq!(records[0], factory);
        assert_eq!(records[1].value(), Value::Text("Привет".into()));
        assert_eq!(records[2].value(), Value::Uri("https://example.org".into()));
        snapshot.field = Some(true);
        assert_eq!(request.validate(&snapshot), Err(Status::Busy));
        snapshot.field = Some(false);
        snapshot.content.clear();
        assert_eq!(request.validate(&snapshot), Err(Status::Conflict));
    }
}
