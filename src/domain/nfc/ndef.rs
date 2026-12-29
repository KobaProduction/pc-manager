use super::Status;

pub const MAX_MESSAGE_BYTES: usize = 2_048;
const BEGIN: u8 = 0x80;
const END: u8 = 0x40;
const CHUNKED: u8 = 0x20;
const SHORT: u8 = 0x10;
const HAS_ID: u8 = 0x08;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub tnf: u8,
    pub kind: Vec<u8>,
    pub id: Vec<u8>,
    pub payload: Vec<u8>,
}

const PAIRING_MIME: &[u8] = b"application/vnd.kobaproduction.pcmanager";
impl Record {
    #[must_use]
    pub fn is_xiaomi_connection(&self) -> bool {
        self.tnf == 4 && self.kind == b"com.xiaomi.mi_connect_service:externaltype"
    }

    #[must_use]
    pub fn phone(nonce: &[u8; 32]) -> Self {
        Self {
            tnf: 2,
            kind: PAIRING_MIME.to_vec(),
            id: Vec::new(),
            payload: nonce.to_vec(),
        }
    }
    #[must_use]
    pub fn phone_token(&self) -> Option<&[u8; 32]> {
        if self.tnf != 2 || self.kind != PAIRING_MIME {
            return None;
        }
        self.payload.as_slice().try_into().ok()
    }

    /// # Errors
    /// Returns invalid data for an empty, non-ASCII or oversized language code.
    pub fn text(text: &str, language: &str) -> Result<Self, Status> {
        if language.is_empty() || language.len() > 63 || !language.is_ascii() {
            return Err(Status::InvalidData);
        }
        let mut payload = vec![byte_length(language.len())?];
        payload.extend_from_slice(language.as_bytes());
        payload.extend_from_slice(text.as_bytes());
        Ok(Self::well_known(b'T', payload))
    }

    /// # Errors
    /// Returns invalid data for an empty URI.
    pub fn uri(uri: &str) -> Result<Self, Status> {
        if uri.is_empty() {
            return Err(Status::InvalidData);
        }
        let mut payload = vec![0];
        payload.extend_from_slice(uri.as_bytes());
        Ok(Self::well_known(b'U', payload))
    }

    pub fn value(&self) -> Value {
        match (self.tnf, self.kind.as_slice()) {
            (1, b"T") => decode_text(&self.payload).map_or(Value::Opaque, Value::Text),
            (1, b"U") => decode_uri(&self.payload).map_or(Value::Opaque, Value::Uri),
            _ => Value::Opaque,
        }
    }

    fn well_known(kind: u8, payload: Vec<u8>) -> Self {
        Self {
            tnf: 1,
            kind: vec![kind],
            id: Vec::new(),
            payload,
        }
    }

    fn valid(&self) -> bool {
        if self.kind.len() > 255 || self.id.len() > 255 || self.payload.len() > MAX_MESSAGE_BYTES {
            return false;
        }
        match self.tnf {
            0 => self.kind.is_empty() && self.id.is_empty() && self.payload.is_empty(),
            1..=4 => !self.kind.is_empty(),
            5 => self.kind.is_empty(),
            _ => false,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Uri(String),
    Opaque,
}

/// # Errors
/// Rejects malformed, oversized or chunked messages.
pub fn decode(bytes: &[u8]) -> Result<Vec<Record>, Status> {
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(Status::InvalidData);
    }
    let mut records = Vec::new();
    let mut remaining = bytes;
    while let Some((&header, bytes)) = remaining.split_first() {
        if (header & BEGIN != 0) != records.is_empty() || header & CHUNKED != 0 {
            return Err(Status::InvalidData);
        }
        let (record, tail) = decode_record(bytes, header).ok_or(Status::InvalidData)?;
        if !record.valid() || (header & END != 0) != tail.is_empty() {
            return Err(Status::InvalidData);
        }
        records.push(record);
        remaining = tail;
    }
    Ok(records)
}

fn payload_length(bytes: &[u8], header: u8) -> Option<(usize, &[u8])> {
    if header & SHORT != 0 {
        let (&len, rest) = bytes.split_first()?;
        Some((usize::from(len), rest))
    } else {
        let (len, rest) = bytes.split_first_chunk::<4>()?;
        Some((usize::try_from(u32::from_be_bytes(*len)).ok()?, rest))
    }
}
fn identifier_length(bytes: &[u8], header: u8) -> Option<(usize, &[u8])> {
    if header & HAS_ID == 0 {
        return Some((0, bytes));
    }
    let (&len, rest) = bytes.split_first()?;
    Some((usize::from(len), rest))
}

fn decode_record(bytes: &[u8], header: u8) -> Option<(Record, &[u8])> {
    let (&kind_size, bytes) = bytes.split_first()?;
    let (payload_size, bytes) = payload_length(bytes, header)?;
    let (id_size, bytes) = identifier_length(bytes, header)?;
    let (kind, bytes) = bytes.split_at_checked(kind_size.into())?;
    let (id, bytes) = bytes.split_at_checked(id_size)?;
    let (payload, tail) = bytes.split_at_checked(payload_size)?;
    Some((
        Record {
            tnf: header & 7,
            kind: kind.to_vec(),
            id: id.to_vec(),
            payload: payload.to_vec(),
        },
        tail,
    ))
}

/// # Errors
/// Rejects invalid record fields and messages exceeding the supported size.
pub fn encode(records: &[Record]) -> Result<Vec<u8>, Status> {
    let mut bytes = Vec::new();
    for (index, record) in records.iter().enumerate() {
        if !record.valid() {
            return Err(Status::InvalidData);
        }
        let mut header = record.tnf;
        if index == 0 {
            header |= BEGIN;
        }
        if index + 1 == records.len() {
            header |= END;
        }
        append_record(&mut bytes, record, header)?;
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err(Status::InvalidData);
        }
    }
    Ok(bytes)
}

fn byte_length(size: usize) -> Result<u8, Status> {
    u8::try_from(size).map_err(|_| Status::InvalidData)
}
fn append_record(bytes: &mut Vec<u8>, record: &Record, header: u8) -> Result<(), Status> {
    append_header(bytes, record, header)?;
    bytes.extend_from_slice(&record.kind);
    bytes.extend_from_slice(&record.id);
    bytes.extend_from_slice(&record.payload);
    Ok(())
}

fn append_header(bytes: &mut Vec<u8>, record: &Record, mut header: u8) -> Result<(), Status> {
    let length = u32::try_from(record.payload.len()).map_err(|_| Status::InvalidData)?;
    let short = u8::try_from(record.payload.len()).ok();
    if short.is_some() {
        header |= SHORT;
    }
    if !record.id.is_empty() {
        header |= HAS_ID;
    }
    bytes.extend_from_slice(&[header, byte_length(record.kind.len())?]);
    match short {
        Some(len) => bytes.push(len),
        None => bytes.extend_from_slice(&length.to_be_bytes()),
    }
    if header & HAS_ID != 0 {
        bytes.push(byte_length(record.id.len())?);
    }
    Ok(())
}

fn decode_text(payload: &[u8]) -> Option<String> {
    let (&header, payload) = payload.split_first()?;
    let text = payload.get(usize::from(header & 0x3f)..)?;
    if header & 0x80 == 0 {
        return String::from_utf8(text.to_vec()).ok();
    }
    decode_utf16(text)
}
fn decode_utf16(text: &[u8]) -> Option<String> {
    let (little_endian, text) = match text {
        [0xff, 0xfe, rest @ ..] => (true, rest),
        [0xfe, 0xff, rest @ ..] => (false, rest),
        _ => (false, text),
    };
    let (pairs, remainder) = text.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let word = if little_endian {
        u16::from_le_bytes
    } else {
        u16::from_be_bytes
    };
    let words: Vec<_> = pairs.iter().copied().map(word).collect();
    String::from_utf16(&words).ok()
}

const PREFIXES: [&str; 36] = [
    "",
    "http://www.",
    "https://www.",
    "http://",
    "https://",
    "tel:",
    "mailto:",
    "ftp://anonymous:anonymous@",
    "ftp://ftp.",
    "ftps://",
    "sftp://",
    "smb://",
    "nfs://",
    "ftp://",
    "dav://",
    "news:",
    "telnet://",
    "imap:",
    "rtsp://",
    "urn:",
    "pop:",
    "sip:",
    "sips:",
    "tftp:",
    "btspp://",
    "btl2cap://",
    "btgoep://",
    "tcpobex://",
    "irdaobex://",
    "file://",
    "urn:epc:id:",
    "urn:epc:tag:",
    "urn:epc:pat:",
    "urn:epc:raw:",
    "urn:epc:",
    "urn:nfc:",
];
fn decode_uri(payload: &[u8]) -> Option<String> {
    let (&code, tail) = payload.split_first()?;
    let prefix = PREFIXES.get(usize::from(code))?;
    Some(format!("{prefix}{}", std::str::from_utf8(tail).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vendor_record(size: usize) -> Record {
        Record {
            tnf: 4,
            kind: b"example.org:tag".to_vec(),
            id: vec![0x10, 0x80],
            payload: vec![0xa5; size],
        }
    }
    #[test]
    fn known_records_decode_and_opaque_ids_survive_short_and_long_payloads() {
        let uri = Record {
            tnf: 1,
            kind: vec![b'U'],
            id: vec![],
            payload: b"\x04example.org".to_vec(),
        };
        let text = Record::text("Привет", "ru").unwrap();
        assert_eq!(uri.value(), Value::Uri("https://example.org".into()));
        assert_eq!(text.value(), Value::Text("Привет".into()));
        for size in [255, 256] {
            let vendor = vendor_record(size);
            let message = [vendor, uri.clone(), text.clone()];
            let bytes = encode(&message).unwrap();
            assert_eq!(bytes[0] & SHORT != 0, size == 255);
            assert_eq!(decode(&bytes), Ok(message.to_vec()));
        }
    }

    #[test]
    fn invalid_message_boundaries_and_partial_records_cannot_be_imported() {
        for bytes in [
            &[0x51, 1, 1, b'U', 0][..],
            &[0x91, 1, 1, b'U', 0],
            &[0xf1, 1, 1, b'U', 0],
            &[0xd1, 1, 2, b'U', 0],
            &[0xd9, 1, 1, 2, b'U', 0],
            &[0xd1, 1, 1, b'U', 0, 0],
        ] {
            assert_eq!(
                decode(bytes),
                Err(Status::InvalidData),
                "accepted {bytes:02x?}"
            );
        }
        assert_eq!(
            decode(&[0; MAX_MESSAGE_BYTES + 1]),
            Err(Status::InvalidData)
        );
    }

    #[test]
    fn rejects_oversized_header_fields_instead_of_truncating() {
        let mut record = vendor_record(1);
        record.id = vec![0; 256];
        assert_eq!(encode(&[record]), Err(Status::InvalidData));
        assert_eq!(
            Record::text("value", &"x".repeat(64)),
            Err(Status::InvalidData)
        );
    }
    #[test]
    fn utf16_respects_byte_order_and_rejects_trailing_half_words() {
        assert_eq!(decode_text(&[128, 0xff, 0xfe, 65, 0]).as_deref(), Some("A"));
        assert_eq!(decode_text(&[128, 0xfe, 0xff, 0, 65]).as_deref(), Some("A"));
        assert_eq!(decode_text(&[128, 0, 65, 0]), None);
    }
}
