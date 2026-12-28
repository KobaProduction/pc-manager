use super::*;
use domain::ChargeLimit;
use domain::Observation;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn fixture_firmware() -> FirmwareObservations {
    FirmwareObservations {
        firmware_warning: None,
        charge_limit: Observation::Ready(ChargeLimit::Protection80),
        performance: Observation::Denied,
        microphone_desired_muted: Observation::Ready(false),
    }
}
fn observed_profile() -> DeviceProfile {
    DeviceProfile {
        manufacturer: "Fixture manufacturer".into(),
        board_model: "Fixture board".into(),
        bios_version: "Fixture BIOS".into(),
        ..Default::default()
    }
}

#[derive(Default, Clone)]
struct Diagnostics {
    reads: Arc<AtomicUsize>,
    busy: Arc<AtomicBool>,
}

impl Diagnostics {
    fn read(&self) -> io::Result<FirmwareObservations> {
        if self.busy.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.reads.fetch_add(1, Ordering::Relaxed);
        Ok(fixture_firmware())
    }
}

async fn check_identity(client: MachineClient, expected: &BuildIdentity, pid: NonZeroU32) {
    assert_eq!(
        client.identity().await.unwrap(),
        MachineIdentity {
            build: expected.clone(),
            pid
        }
    );
    assert_eq!(client.profile(expected).await.unwrap(), observed_profile());
}

async fn reject_wrong_build(client: MachineClient, expected: &BuildIdentity) {
    let wrong_build = BuildIdentity {
        build: format!("g{}", "c".repeat(40)),
        ..expected.clone()
    };
    assert_eq!(
        client.profile(&wrong_build).await.unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        client.firmware(&wrong_build).await.unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

async fn check_busy(client: MachineClient, expected: &BuildIdentity, diagnostics: &Diagnostics) {
    assert_eq!(client.firmware(expected).await.unwrap(), fixture_firmware());
    assert_eq!(diagnostics.reads.load(Ordering::Relaxed), 1);
    diagnostics.busy.store(true, Ordering::Relaxed);
    assert_eq!(
        client.firmware(expected).await.unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    diagnostics.busy.store(false, Ordering::Relaxed);
}

async fn simultaneous_reads(client: MachineClient, expected: &BuildIdentity, pid: NonZeroU32) {
    // The resident status feed and its sampler both connect on the same tick.
    let (health, profile, firmware) = tokio::join!(
        client.identity(),
        client.profile(expected),
        client.firmware(expected),
    );
    assert_eq!(health.unwrap().pid, pid);
    assert_eq!(profile.unwrap(), observed_profile());
    assert_eq!(
        firmware.unwrap().charge_limit,
        Observation::Ready(ChargeLimit::Protection80)
    );
}

async fn reject_wrong_pid(pid: NonZeroU32) {
    let live_pipe = connect_when_available(&development_endpoint(pid), open_diagnostics)
        .await
        .unwrap();
    let other_pid = NonZeroU32::new(pid.get().wrapping_add(1)).unwrap_or(NonZeroU32::MIN);
    assert_eq!(
        authenticate_pipe(&live_pipe, other_pid).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    drop(live_pipe);
}

fn start(expected: BuildIdentity, reader: Diagnostics) -> tokio::task::JoinHandle<io::Result<()>> {
    let server = MachineServer::bind_development(expected).unwrap();
    tokio::spawn(server.run(|| Ok(observed_profile()), move || reader.read()))
}

#[tokio::test]
async fn confirms_pipe_pid_and_checks_profile_build_identity() {
    let expected = BuildIdentity {
        version: "1.2.11".into(),
        build: format!("g{}", "b".repeat(40)),
    };
    let pid = NonZeroU32::new(std::process::id()).unwrap();
    let diagnostics = Diagnostics::default();
    let task = start(expected.clone(), diagnostics.clone());
    let client = MachineClient::Development(pid);
    check_identity(client, &expected, pid).await;
    reject_wrong_build(client, &expected).await;
    assert_eq!(diagnostics.reads.load(Ordering::Relaxed), 0);
    check_busy(client, &expected, &diagnostics).await;
    simultaneous_reads(client, &expected, pid).await;
    reject_wrong_pid(pid).await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
}
