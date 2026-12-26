use super::{Status, ndef};

const NDEF_TLV: u8 = 0x03;
const TERMINATOR: u8 = 0xfe;

pub struct Image<'a> {
    memory: &'a [u8],
    offset: usize,
    end: usize,
    limit: usize,
    terminator: bool,
    writable: bool,
    message: &'a [u8],
}

impl<'a> Image<'a> {
    /// # Errors
    /// Rejects invalid capacity information, a missing NDEF TLV or a truncated TLV.
    pub fn parse(memory: &'a [u8]) -> Result<Self, Status> {
        let (start, limit) = bounds(memory).ok_or(Status::InvalidData)?;
        let (offset, message) = find_message(&memory[..limit], start).ok_or(Status::InvalidData)?;
        let end = offset + message.header_size + message.content.len();
        Ok(Self {
            memory,
            offset,
            end,
            limit,
            terminator: end < limit && memory[end] == TERMINATOR,
            writable: memory[1].trailing_zeros() >= 2,
            message: message.content,
        })
    }

    #[must_use]
    pub fn message(&self) -> &'a [u8] {
        self.message
    }

    #[must_use]
    pub fn capacity(&self) -> usize {
        self.limit - self.offset
    }

    #[must_use]
    pub fn writable(&self) -> bool {
        self.writable
    }

    #[must_use]
    pub fn max_content(&self) -> usize {
        let space = self.capacity() - usize::from(self.terminator);
        if space >= 259 {
            space - 4
        } else {
            space.saturating_sub(2).min(254)
        }
    }

    /// # Errors
    /// Rejects read-only tags, invalid messages and replacements that cannot fit safely.
    pub fn plan_replace(&self, content: &[u8]) -> Result<WritePlan, Status> {
        if !self.writable {
            return Err(Status::ReadOnly);
        }
        if content.len() > self.max_content() || ndef::decode(content).is_err() {
            return Err(Status::InvalidData);
        }
        let mut result = self.memory.to_vec();
        let replacement = tlv(content)?;
        let end = self.offset + replacement.len();
        result[self.offset..end].copy_from_slice(&replacement);
        if self.terminator {
            result[end] = self.memory[self.end];
        }

        self.stage(result)
    }
    fn stage(&self, result: Vec<u8>) -> Result<WritePlan, Status> {
        let length_offset = self.offset + 1;
        let block_start = length_offset / 4 * 4;
        let commit = block_start..block_start + 4;
        if commit.end > self.memory.len() {
            return Err(Status::InvalidData);
        }
        let mut invalidated = self.memory.to_vec();
        invalidated[length_offset] = 0;
        let mut staged = result.clone();
        staged[commit.clone()].copy_from_slice(&invalidated[commit]);
        Ok(WritePlan {
            invalidated,
            staged,
            result,
        })
    }
}

pub struct WritePlan {
    pub invalidated: Vec<u8>,
    pub staged: Vec<u8>,
    pub result: Vec<u8>,
}

fn bounds(memory: &[u8]) -> Option<(usize, usize)> {
    let fields = memory.first_chunk::<8>()?;
    if !matches!(fields[0], 0xe1 | 0xe2) || fields[1] & 0xf0 != 0x40 || fields[1] & 0x0c != 0 {
        return None;
    }
    let (start, units) = match fields[2] {
        0 => (8, usize::from(u16::from_be_bytes([fields[6], fields[7]]))),
        units => (4, usize::from(units)),
    };
    let limit = start + units * 8;
    (units > 0 && limit <= memory.len()).then_some((start, limit))
}

struct Tlv<'a> {
    header_size: usize,
    content: &'a [u8],
}
fn find_message(memory: &[u8], mut offset: usize) -> Option<(usize, Tlv<'_>)> {
    loop {
        match *memory.get(offset)? {
            TERMINATOR => return None,
            0 => offset += 1,
            NDEF_TLV => return Some((offset, read_tlv(memory, offset)?)),
            _ => {
                let tlv = read_tlv(memory, offset)?;
                offset += tlv.header_size + tlv.content.len();
            }
        }
    }
}

fn read_tlv(memory: &[u8], offset: usize) -> Option<Tlv<'_>> {
    let (&length, tail) = memory.get(offset + 1..)?.split_first()?;
    let (length, header_size, value) = match length {
        0xff => {
            let (bytes, value) = tail.split_first_chunk::<2>()?;
            (usize::from(u16::from_be_bytes(*bytes)), 4, value)
        }
        size => (usize::from(size), 2, tail),
    };
    Some(Tlv {
        header_size,
        content: value.get(..length)?,
    })
}

fn tlv(content: &[u8]) -> Result<Vec<u8>, Status> {
    let length = u16::try_from(content.len()).map_err(|_| Status::InvalidData)?;
    let mut encoded = vec![NDEF_TLV];
    if let Ok(size @ 0..=254) = u8::try_from(length) {
        encoded.push(size);
    } else {
        encoded.push(0xff);
        encoded.extend_from_slice(&length.to_be_bytes());
    }
    encoded.extend_from_slice(content);
    Ok(encoded)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn initial_image() -> (ndef::Record, Vec<u8>) {
        let factory = ndef::Record {
            tnf: 4,
            kind: b"com.xiaomi.mi_connect_service:externaltype".to_vec(),
            id: Vec::new(),
            payload: vec![10, 75, 4, 9],
        };
        let old = ndef::encode(std::slice::from_ref(&factory)).unwrap();
        let mut memory = vec![0x88; 1_032];
        memory[..8].copy_from_slice(&[0xe2, 0x40, 0, 0, 0, 0, 0, 128]);
        let initial = tlv(&old).unwrap();
        memory[8..8 + initial.len()].copy_from_slice(&initial);
        memory[8 + initial.len()] = TERMINATOR;
        (factory, memory)
    }
    #[test]
    fn stages_extended_ndef_without_exposing_a_partial_message() {
        let (factory, memory) = initial_image();
        let screen_text = "Текст NFC — ".repeat(20);
        let message = ndef::encode(&[
            factory.clone(),
            ndef::Record::text(&screen_text, "ru").unwrap(),
        ])
        .unwrap();
        let image = Image::parse(&memory).unwrap();
        let plan = image.plan_replace(&message).unwrap();
        for stage in [&plan.invalidated, &plan.staged] {
            assert!(Image::parse(stage).unwrap().message().is_empty());
        }
        let committed = Image::parse(&plan.result).unwrap();
        let records = ndef::decode(committed.message()).unwrap();
        assert_eq!(records[0], factory);
        assert_eq!(records[1].value(), ndef::Value::Text(screen_text));
        assert_eq!(plan.result[8 + 4 + message.len()], TERMINATOR);
        assert_eq!(plan.result.last(), memory.last());
    }
    #[test]
    fn scans_padding_and_other_tlvs_without_reading_past_declared_capacity() {
        let mut memory = [
            0xe1, 0x40, 1, 0, 0, 0x02, 1, 42, 3, 1, 99, TERMINATOR, 0, 0, 0,
        ];
        assert_eq!(Image::parse(&memory).unwrap().message(), &[99]);
        memory[9] = 3;
        assert!(matches!(Image::parse(&memory), Err(Status::InvalidData)));
    }
    #[test]
    fn tlv_switches_to_extended_length_at_the_reserved_marker() {
        assert_eq!(&tlv(&[0; 254]).unwrap()[..2], &[3, 254]);
        assert_eq!(&tlv(&[0; 255]).unwrap()[..4], &[3, 255, 0, 255]);
        assert_eq!(tlv(&vec![0; 65536]), Err(Status::InvalidData));
    }
}
