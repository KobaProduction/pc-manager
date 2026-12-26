//! Serialize a single optimistic NFC write with a fresh read before and after.
use domain::nfc::{Snapshot, Status, WriteRequest};

pub trait TagPort {
    fn read(&mut self) -> Snapshot;
    /// # Errors
    /// Reports the device status, including uncertainty after partial programming.
    fn program(&self, request: &WriteRequest) -> Result<(), Status>;
}

pub fn write(tag: &mut impl TagPort, request: &WriteRequest) -> (Status, Snapshot) {
    let current = tag.read();
    if let Err(status) = request.validate(&current) {
        return (status, current);
    }
    let result = tag.program(request);
    let mut observed = tag.read();
    let status = match result {
        Ok(()) if observed.status == Status::Ready && observed.content == request.content => {
            Status::Ready
        }
        Ok(()) | Err(Status::UnknownOutcome) => {
            observed.status = Status::UnknownOutcome;
            observed.writable = false;
            Status::UnknownOutcome
        }
        Err(status) => status,
    };
    (status, observed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Device {
        attempted: Cell<bool>,
        result: Result<(), Status>,
        before: Vec<u8>,
        after: Vec<u8>,
    }
    impl TagPort for Device {
        fn read(&mut self) -> Snapshot {
            Snapshot {
                status: Status::Ready,
                writable: true,
                max_content_size: 128,
                field: Some(false),
                content: if self.attempted.get() {
                    self.after.clone()
                } else {
                    self.before.clone()
                },
                ..Snapshot::default()
            }
        }
        fn program(&self, _: &WriteRequest) -> Result<(), Status> {
            self.attempted.set(true);
            self.result
        }
    }

    fn replacement() -> WriteRequest {
        WriteRequest {
            expected: vec![],
            content: b"\xd1\x01\x02U\x00a".to_vec(),
        }
    }

    fn device() -> Device {
        Device {
            attempted: Cell::new(false),
            result: Ok(()),
            before: vec![],
            after: replacement().content,
        }
    }

    #[test]
    fn conflict_prevents_hardware_write() {
        let mut tag = device();
        tag.before.push(1);
        assert_eq!(write(&mut tag, &replacement()).0, Status::Conflict);
        assert!(!tag.attempted.get());
    }

    #[test]
    fn only_a_confirmed_write_and_matching_readback_succeed() {
        let mut tag = device();
        assert_eq!(write(&mut tag, &replacement()).0, Status::Ready);
        let mut partial = device();
        partial.result = Err(Status::UnknownOutcome);
        let mut mismatched = device();
        mismatched.after.clear();
        for mut tag in [partial, mismatched] {
            let (status, observed) = write(&mut tag, &replacement());
            assert_eq!(status, Status::UnknownOutcome);
            assert_eq!(observed.status, status);
            assert!(!observed.writable);
        }
    }
}
