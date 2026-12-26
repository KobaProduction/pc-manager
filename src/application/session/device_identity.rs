use sha2::{Digest, Sha256};

pub trait MachineIdentitySource {
    fn machine_guid(&self) -> Option<String>;
    fn board_serial(&self) -> Option<String>;
    fn computer_name(&self) -> Option<String>;
}

pub struct DeviceIdentity {
    pub id: String,
    pub name: String,
}

pub fn identify(source: &impl MachineIdentitySource) -> Option<DeviceIdentity> {
    let name = source
        .computer_name()
        .unwrap_or_else(|| String::from("Koba PC"));
    let machine = domain::device_identity::select_machine_identity(
        source.board_serial(),
        source.machine_guid(),
    )?;
    let mut digest = Sha256::new();
    digest.update(b"pc-manager-device-v1");
    digest.update([0]);
    digest.update(machine.as_bytes());
    Some(DeviceIdentity {
        id: format!("{:x}", digest.finalize()),
        name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture {
        board: Option<String>,
        os: Option<String>,
    }
    impl MachineIdentitySource for Fixture {
        fn board_serial(&self) -> Option<String> {
            self.board.clone()
        }
        fn machine_guid(&self) -> Option<String> {
            self.os.clone()
        }
        fn computer_name(&self) -> Option<String> {
            Some(String::from("Mutable hostname"))
        }
    }
    #[test]
    fn hardware_preferred_over_os() {
        let source = Fixture {
            board: Some(String::from("MB-ABC123")),
            os: Some(String::from("os-id")),
        };
        let hardware = identify(&source).unwrap();
        let os_only = identify(&Fixture {
            board: None,
            os: source.os,
        })
        .unwrap();
        assert_ne!(hardware.id, os_only.id);
    }
    #[test]
    fn missing_stable_identity_is_not_hostname() {
        assert!(
            identify(&Fixture {
                board: None,
                os: None
            })
            .is_none()
        );
    }
}
