use crate::{
    firmware,
    host::{NativeBattery, NativeFirmware},
    policy, smb,
};
use domain::{
    controls::{FirmwareCommand, Outcome},
    firmware::FirmwareObservations,
};
use interprocess_communication::{
    installed::machine_policy_directory,
    machine::{MachineClient, MachineServer, SERVICE_NAME},
    read_build_identity,
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    num::NonZeroU32,
    path::Path,
    sync::{Arc, Mutex, TryLockError},
    time::Duration,
};
use tokio::sync::watch;
use windows_service::{
    define_windows_service,
    service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle},
    service_dispatcher,
};

type Authority = Arc<Mutex<policy::Authority<NativeFirmware, NativeBattery>>>;

const USAGE: &str = concat!(
    "pc-manager-core --service | --probe | --probe-firmware\n",
    "pc-manager-core --development <build-identity.json>\n",
    "pc-manager-core --firmware-installed <build-identity.json>\n",
    "pc-manager-core --profile-development <pid> <build-identity.json>\n",
    "pc-manager-core --firmware-development <pid> <build-identity.json>"
);

pub fn run() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [mode] if mode == "--service" => {
            service_dispatcher::start(SERVICE_NAME, ffi_main).map_err(io::Error::other)
        }
        [mode] if mode == "--probe-firmware" => {
            println!("{:#?}", firmware::read()?);
            Ok(())
        }
        _ => runtime()?.block_on(diagnostics(&args)),
    }
}

async fn diagnostics(args: &[OsString]) -> io::Result<()> {
    match args {
        [mode] if mode == "--probe" => {
            println!("{:#?}", MachineClient::Installed.identity().await?);
        }
        [mode, manifest] if mode == "--development" => {
            return development(Path::new(manifest)).await;
        }
        [mode, manifest] if mode == "--firmware-installed" => {
            let expected = read_build_identity(Path::new(manifest))?;
            println!("{:#?}", MachineClient::Installed.firmware(&expected).await?);
        }
        [mode, pid, manifest] => return probe(mode, pid, Path::new(manifest)).await,
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    }
    Ok(())
}

async fn probe(mode: &OsStr, pid: &OsStr, manifest: &Path) -> io::Result<()> {
    if mode != "--profile-development" && mode != "--firmware-development" {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE));
    }
    let pid = pid
        .to_str()
        .and_then(|pid| pid.parse::<NonZeroU32>().ok())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "expected Windows process ID")
        })?;
    let client = MachineClient::Development(pid);
    let expected = read_build_identity(manifest)?;
    if mode == "--profile-development" {
        println!("{:#?}", client.profile(&expected).await?);
    } else {
        println!("{:#?}", client.firmware(&expected).await?);
    }
    Ok(())
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        // Keep a worker available across the ten-second guard interval, including timer jitter.
        .thread_keep_alive(Duration::from_mins(1))
        .enable_all()
        .build()
}

async fn development(manifest: &Path) -> io::Result<()> {
    let server = MachineServer::bind_development(read_build_identity(manifest)?)?;
    println!("{}", serde_json::json!({"pid": std::process::id()}));
    io::stdout().flush()?;
    tokio::select! {
        result = server.run(smb::read, firmware::read) => result,
        signal = tokio::signal::ctrl_c() => signal,
    }
}

define_windows_service!(ffi_main, service_main);

fn service_main(_: Vec<OsString>) {
    if let Err(error) = serve_installed() {
        eprintln!("Koba machine service: {error}");
    }
}

fn register(request_stop: watch::Sender<bool>) -> io::Result<ServiceStatusHandle> {
    service_control_handler::register(SERVICE_NAME, move |event| match event {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            request_stop.send_replace(true);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })
    .map_err(io::Error::other)
}

fn serve_installed() -> io::Result<()> {
    let (request_stop, stop) = watch::channel(false);
    let handle = register(request_stop)?;
    report(handle, ServiceState::StartPending, 0)?;
    let result = runtime().and_then(|runtime| {
        let result = runtime.block_on(serve(handle, stop));
        runtime.shutdown_timeout(Duration::from_secs(2));
        result
    });
    let exit = if result.is_ok() { 0 } else { 31 };
    report(handle, ServiceState::Stopped, exit)?;
    result
}

fn open_authority() -> io::Result<Authority> {
    let owner = policy::Authority::open(
        machine_policy_directory()?,
        NativeFirmware,
        NativeBattery::default(),
    )?;
    Ok(Arc::new(Mutex::new(owner)))
}

fn bind(writes: Authority) -> io::Result<MachineServer> {
    let manifest = std::env::current_exe()?.with_file_name("build-identity.json");
    let server = MachineServer::bind_installed(read_build_identity(&manifest)?)?;
    Ok(server.with_mutations(move |command| apply(&writes, command)))
}

fn apply(owner: &Authority, command: FirmwareCommand) -> Outcome {
    match owner.try_lock() {
        Ok(authority) => authority.apply(command),
        Err(TryLockError::WouldBlock) => Outcome::Busy,
        Err(TryLockError::Poisoned(_)) => Outcome::Unknown,
    }
}

fn observe(owner: &Authority) -> io::Result<FirmwareObservations> {
    match owner.try_lock() {
        Ok(authority) => authority.read(),
        Err(TryLockError::WouldBlock) => Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "machine policy is busy",
        )),
        Err(TryLockError::Poisoned(_)) => Err(io::Error::other("machine policy is unavailable")),
    }
}

async fn serve(handle: ServiceStatusHandle, mut stop: watch::Receiver<bool>) -> io::Result<()> {
    let authority = open_authority()?;
    let server = bind(Arc::clone(&authority))?;
    let reads = Arc::clone(&authority);
    let slot = server.firmware_slot();
    report(handle, ServiceState::Running, 0)?;
    tokio::select! {
        result = server.run(smb::read, move || observe(&reads)) => result,
        result = maintain_charge(authority, slot) => result,
        signal = stop.wait_for(|requested| *requested) => {
            signal.map_err(io::Error::other)?;
            report(handle, ServiceState::StopPending, 0)
        },
    }
}

async fn maintain_charge(
    authority: Authority,
    slot: Arc<tokio::sync::Mutex<()>>,
) -> io::Result<()> {
    let mut timer = tokio::time::interval(Duration::from_secs(10));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        // Join the same FIFO as mutations so periodic reads cannot starve the cutoff check.
        let guard = Arc::clone(&slot).lock_owned().await;
        let worker = Arc::clone(&authority);
        tokio::task::spawn_blocking(move || {
            let _slot = guard;
            check_charge(&worker)
        })
        .await
        .map_err(io::Error::other)??;
    }
}

fn check_charge(worker: &Authority) -> io::Result<()> {
    // Report a poisoned authority to SCM instead of silently abandoning the guard.
    let mut authority = worker
        .lock()
        .map_err(|_| io::Error::other("machine policy is unavailable"))?;
    authority.maintain(true);
    Ok(())
}

#[tokio::test]
async fn poisoned_policy_stops_the_guard_for_service_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let policy = policy::Authority::open(
        dir.path().to_owned(),
        NativeFirmware,
        NativeBattery::default(),
    )
    .unwrap();
    let owner = Arc::new(Mutex::new(policy));
    let _ = std::panic::catch_unwind(|| {
        let _guard = owner.lock().unwrap();
        panic!("simulated firmware worker failure")
    });
    let guard = maintain_charge(owner, Arc::default());
    let result = tokio::time::timeout(Duration::from_secs(3), guard).await;
    assert!(matches!(result, Ok(Err(_))));
}

fn accepted_controls(state: ServiceState) -> ServiceControlAccept {
    if state == ServiceState::Running {
        ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
    } else {
        ServiceControlAccept::empty()
    }
}

fn report(handle: ServiceStatusHandle, state: ServiceState, exit: u32) -> io::Result<()> {
    let pending = matches!(
        state,
        ServiceState::StartPending | ServiceState::StopPending
    );
    let status = ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accepted_controls(state),
        exit_code: ServiceExitCode::Win32(exit),
        checkpoint: u32::from(pending),
        wait_hint: if pending {
            Duration::from_secs(3)
        } else {
            Duration::ZERO
        },
        process_id: None,
    };
    handle.set_service_status(status).map_err(io::Error::other)
}
