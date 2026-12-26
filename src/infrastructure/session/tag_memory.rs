use std::time::{Duration, Instant};

use domain::nfc::{Snapshot, Status, WriteRequest, type5::Image};

const USER_BYTES: usize = 2_044;
const SESSION_STATUS: u16 = 0x10a0;

pub fn unavailable(status: Status) -> Snapshot {
    let present = status != Status::Absent;
    Snapshot {
        status,
        present,
        name: if present {
            "NXP NTAG5".into()
        } else {
            String::new()
        },
        ..Snapshot::default()
    }
}

fn block_address(index: usize) -> Result<[u8; 2], Status> {
    Ok(u16::try_from(index)
        .map_err(|_| Status::InvalidData)?
        .to_be_bytes())
}

pub trait TagMemory {
    fn exchange(&self, input: &[u8], reply: &mut [u8]) -> Result<(), Status>;
    fn write_bytes(&self, input: &[u8]) -> Result<(), Status>;
    fn native_events(&self) -> bool;

    fn snapshot(&self) -> Result<Snapshot, Status> {
        let field = self
            .register(SESSION_STATUS)
            .ok()
            .map(|value| value & 1 != 0);
        let bytes = self.image()?;
        let image = Image::parse(&bytes)?;
        Ok(Snapshot {
            status: Status::Ready,
            present: true,
            name: "NXP NTAG5".into(),
            field,
            capacity: image.capacity(),
            max_content_size: image.max_content(),
            writable: image.writable() && field.is_some(),
            event_driven: self.native_events(),
            content: image.message().to_vec(),
            ..Default::default()
        })
    }

    fn write_message(&self, request: &WriteRequest) -> Result<(), Status> {
        let before = self.image()?;
        let image = Image::parse(&before)?;
        if image.message() != request.expected {
            return Err(Status::Conflict);
        }
        let plan = image.plan_replace(&request.content)?;
        if self.register(SESSION_STATUS)? & 1 != 0 {
            return Err(Status::Busy);
        }
        self.program_changes(&before, &plan.invalidated)?;
        self.program_changes(&plan.invalidated, &plan.staged)?;
        self.program_changes(&plan.staged, &plan.result)
    }

    fn image(&self) -> Result<Vec<u8>, Status> {
        // The last block is an RF-only counter. The host never addresses it.
        let mut bytes = vec![0_u8; USER_BYTES];
        for (index, group) in bytes.chunks_mut(64).enumerate() {
            let address = block_address(index * 16)?;
            self.exchange(&address, group)?;
        }
        Ok(bytes)
    }

    fn program_changes(&self, before: &[u8], after: &[u8]) -> Result<(), Status> {
        for (index, (old, next)) in before
            .chunks_exact(4)
            .zip(after.chunks_exact(4))
            .enumerate()
        {
            if old == next {
                continue;
            }
            let address = block_address(index)?;
            self.program_block(address, next)
                .map_err(|_| Status::UnknownOutcome)?;
        }
        Ok(())
    }

    fn program_block(&self, address: [u8; 2], next: &[u8]) -> Result<(), Status> {
        let mut bytes = [0; 6];
        bytes[..2].copy_from_slice(&address);
        bytes[2..].copy_from_slice(next);
        self.write_bytes(&bytes)?;
        self.finish_programming()?;
        let mut observed = [0; 4];
        self.exchange(&address, &mut observed)?;
        if observed != next {
            return Err(Status::UnknownOutcome);
        }
        Ok(())
    }

    fn finish_programming(&self) -> Result<(), Status> {
        let deadline = Instant::now() + Duration::from_millis(20);
        // The EEPROM exposes a busy register and no completion interrupt.
        for _ in 0..64 {
            let value = self.register(SESSION_STATUS)?;
            if value & 0x40 != 0 {
                return Err(Status::Failed);
            }
            if value & 0x80 == 0 {
                return Ok(());
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        Err(Status::TimedOut)
    }

    fn register(&self, register: u16) -> Result<u8, Status> {
        let address = register.to_be_bytes();
        let mut value = [0];
        self.exchange(&[address[0], address[1], 0], &mut value)?;
        Ok(value[0])
    }
}
