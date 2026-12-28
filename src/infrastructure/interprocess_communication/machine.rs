//! Windows machine diagnostics with explicit named-pipe server authentication.

use std::{io, num::NonZeroU32, os::windows::io::AsRawHandle, ptr, sync::Arc};

use domain::{
    BuildIdentity,
    controls::{Control, FirmwareCommand, Outcome},
    device_profile::DeviceProfile,
    firmware::FirmwareObservations,
};
use serde::Deserialize;
use serde_json::json;
use tokio::{
    io::AsyncWriteExt,
    net::windows::named_pipe::{NamedPipeClient, NamedPipeServer},
    sync::Mutex,
    time::timeout,
};
use tokio_util::codec::FramedRead;
use windows_service::{
    service::{ServiceAccess, ServiceState},
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_WRITE_DATA, OPEN_EXISTING,
        SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
    },
    System::Pipes::GetNamedPipeServerProcessId,
};

use crate::{
    REFRESH_DEADLINE, START_DEADLINE, bounded,
    controls::{Reply, Request, command_frame, reply_frame},
    next_frame,
    windows_pipe::{UserPipeListener, connect_when_available},
    wire::{FrameCodec, STATUS_FRAME_LIMIT, WireIdentity, WireProfile, invalid, send_json},
};

mod session_access;
pub use session_access::allow_service_identity_check;
mod authorization;
use authorization::can_write;
mod firmware;
use firmware::FirmwareResult;
#[cfg(test)]
mod tests;

pub const SERVICE_NAME: &str = "pc-manager-core";
const SERVICE_PIPE: &str = "KobaProduction.PcManager.Rust.Machine";
const PROFILE_FRAME_LIMIT: usize = 8_192;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MachineIdentity {
    pub build: BuildIdentity,
    pub pid: NonZeroU32,
}

#[derive(Clone, Copy)]
pub enum MachineClient {
    Installed,
    Development(NonZeroU32),
}

impl MachineClient {
    /// # Errors
    /// Reports authentication or transport failures and invalid or late firmware replies.
    pub async fn change_guarded(
        self,
        expected: &BuildIdentity,
        command: FirmwareCommand,
        authorized: impl FnOnce() -> bool,
    ) -> io::Result<Outcome> {
        let frame = command_frame(expected, Control::Firmware(command))?;
        let (mut pipe, _) = bounded(self.connect()).await?;
        if !authorized() {
            return Ok(Outcome::Denied);
        }
        bounded(pipe.write_all(&frame)).await?;
        let mut reader = FramedRead::new(pipe, FrameCodec(STATUS_FRAME_LIMIT));
        let frame = timeout(REFRESH_DEADLINE, next_frame(&mut reader)).await??;
        Reply::decode(&frame, expected)
    }

    async fn connect(self) -> io::Result<(NamedPipeClient, NonZeroU32)> {
        let endpoint = match self {
            Self::Installed => SERVICE_PIPE.to_owned(),
            Self::Development(pid) => development_endpoint(pid),
        };
        let pipe = connect_when_available(&endpoint, open_diagnostics).await?;
        let expected = match self {
            Self::Installed => tokio::task::spawn_blocking(installed_service_pid)
                .await
                .map_err(io::Error::other)??,
            Self::Development(pid) => pid,
        };
        authenticate_pipe(&pipe, expected)?;
        Ok((pipe, expected))
    }

    /// # Errors
    /// Reports authentication failures, connection errors or an invalid machine identity.
    pub async fn identity(self) -> io::Result<MachineIdentity> {
        bounded(async {
            let (mut pipe, pid) = self.connect().await?;
            pipe.write_all(b"PCM/1 PING\n").await?;
            let mut reader = FramedRead::new(pipe, FrameCodec(STATUS_FRAME_LIMIT));
            parse_ping(&next_frame(&mut reader).await?, pid)
        })
        .await
    }

    /// # Errors
    /// Fails if the peer or build differs, the profile is unavailable or the exchange fails.
    pub async fn profile(self, expected: &BuildIdentity) -> io::Result<DeviceProfile> {
        bounded(async {
            let (mut pipe, pid) = self.connect().await?;
            pipe.write_all(b"PCM/1 PROFILE\n").await?;
            let mut reader = FramedRead::new(pipe, FrameCodec(PROFILE_FRAME_LIMIT));
            let reply: ProfileReply =
                serde_json::from_str(&next_frame(&mut reader).await?).map_err(invalid)?;
            reply.peer.verify(pid, expected)?;
            reply
                .profile
                .map(DeviceProfile::from)
                .ok_or_else(|| io::Error::other("machine profile unavailable"))
        })
        .await
    }

    /// # Errors
    /// Returns authentication, transport, compatibility, busy and firmware read errors.
    pub async fn firmware(self, expected: &BuildIdentity) -> io::Result<FirmwareObservations> {
        self.read_firmware(expected, false).await
    }

    /// Check write admission on the same connection without sending a mutation.
    /// # Errors
    /// Returns the same transport and read errors as firmware diagnostics.
    pub async fn session_firmware(
        self,
        expected: &BuildIdentity,
    ) -> io::Result<FirmwareObservations> {
        self.read_firmware(expected, true).await
    }

    async fn read_firmware(
        self,
        expected: &BuildIdentity,
        session: bool,
    ) -> io::Result<FirmwareObservations> {
        let (mut pipe, pid) = bounded(self.connect()).await?;
        let request = format!("PCM/1 FIRMWARE {} {}\n", expected.version, expected.build);
        bounded(pipe.write_all(request.as_bytes())).await?;
        let mut reader = FramedRead::new(pipe, FrameCodec(PROFILE_FRAME_LIMIT));
        let frame = timeout(REFRESH_DEADLINE, next_frame(&mut reader)).await??;
        let reply: FirmwareReply = serde_json::from_str(&frame).map_err(invalid)?;
        reply.peer.verify(pid, expected)?;
        reply
            .data
            .sample(session && matches!(self, Self::Installed) && !reply.writer_allowed)
    }
}

fn development_endpoint(pid: NonZeroU32) -> String {
    format!("{SERVICE_PIPE}.Dev.{pid}")
}

fn installed_service_pid() -> io::Result<NonZeroU32> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(io::Error::other)?;
    let service = manager
        .open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS)
        .map_err(io::Error::other)?;
    let status = service.query_status().map_err(io::Error::other)?;
    if status.current_state != ServiceState::Running {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "machine service is not running",
        ));
    }
    status
        .process_id
        .and_then(NonZeroU32::new)
        .ok_or_else(|| invalid("invalid machine service PID"))
}

// Ask for FILE_WRITE_DATA directly to avoid requiring the pipe-instance right.
#[allow(unsafe_code)]
fn open_diagnostics(path: &str) -> io::Result<NamedPipeClient> {
    let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_GENERIC_READ | FILE_WRITE_DATA,
            0,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // The successfully opened handle is owned by the Tokio client after this call.
    unsafe { NamedPipeClient::from_raw_handle(handle) }
}

#[allow(unsafe_code)]
fn authenticate_pipe(pipe: &NamedPipeClient, expected: NonZeroU32) -> io::Result<()> {
    let mut actual = 0;
    // The pipe handle is live and the output points to a writable Windows DWORD.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &raw mut actual) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if actual != expected.get() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected machine pipe server",
        ));
    }
    Ok(())
}

fn parse_ping(line: &str, pid: NonZeroU32) -> io::Result<MachineIdentity> {
    match line.split(' ').collect::<Vec<_>>().as_slice() {
        ["PCM/1", "PONG", version, build, server] if server.parse::<NonZeroU32>() == Ok(pid) => {
            Ok(MachineIdentity {
                build: BuildIdentity {
                    version: (*version).into(),
                    build: (*build).into(),
                },
                pid,
            })
        }
        _ => Err(invalid("invalid machine status frame")),
    }
}

pub struct MachineServer {
    listener: UserPipeListener,
    identity: Arc<BuildIdentity>,
    mutate: Option<Mutation>,
    firmware_slot: Arc<Mutex<()>>,
}

type Mutation = Arc<dyn Fn(FirmwareCommand) -> Outcome + Send + Sync>;
type FirmwareRead = Arc<dyn Fn() -> io::Result<FirmwareObservations> + Send + Sync>;

impl MachineServer {
    /// # Errors
    /// Fails if the machine diagnostics endpoint cannot be secured and claimed.
    pub fn bind_installed(identity: BuildIdentity) -> io::Result<Self> {
        Ok(Self {
            listener: UserPipeListener::bind_machine_diagnostics(SERVICE_PIPE)?,
            identity: Arc::new(identity),
            mutate: None,
            firmware_slot: Arc::new(Mutex::new(())),
        })
    }

    /// # Errors
    /// Returns errors obtaining the PID or claiming the process-specific endpoint.
    pub fn bind_development(identity: BuildIdentity) -> io::Result<Self> {
        let pid = NonZeroU32::new(std::process::id())
            .ok_or_else(|| invalid("invalid development PID"))?;
        Ok(Self {
            listener: UserPipeListener::bind(&development_endpoint(pid))?,
            identity: Arc::new(identity),
            mutate: None,
            firmware_slot: Arc::new(Mutex::new(())),
        })
    }

    #[must_use]
    pub fn with_mutations(
        mut self,
        mutate: impl Fn(FirmwareCommand) -> Outcome + Send + Sync + 'static,
    ) -> Self {
        self.mutate = Some(Arc::new(mutate));
        self
    }

    #[must_use]
    pub fn firmware_slot(&self) -> Arc<Mutex<()>> {
        self.firmware_slot.clone()
    }

    /// # Errors
    /// Propagates listener failures that prevent serving machine requests.
    pub async fn run(
        self,
        profile: fn() -> io::Result<DeviceProfile>,
        firmware: impl Fn() -> io::Result<FirmwareObservations> + Send + Sync + 'static,
    ) -> io::Result<()> {
        let identity = self.identity;
        let reads = Arc::new(MachineReads {
            profile,
            firmware: Arc::new(firmware),
            mutate: self.mutate,
            firmware_slot: self.firmware_slot,
        });
        self.listener
            .serve(8, move |pipe| handle(pipe, identity.clone(), reads.clone()))
            .await
    }
}

struct MachineReads {
    profile: fn() -> io::Result<DeviceProfile>,
    firmware: FirmwareRead,
    mutate: Option<Mutation>,
    firmware_slot: Arc<Mutex<()>>,
}

impl MachineReads {
    async fn firmware(&self, supplied: &str, identity: &BuildIdentity) -> FirmwareResult {
        if supplied.split_once(' ') != Some((&identity.version, &identity.build)) {
            return FirmwareResult::Incompatible;
        }
        let Ok(slot) = self.firmware_slot.clone().try_lock_owned() else {
            return FirmwareResult::Busy;
        };
        let read = self.firmware.clone();
        let job = tokio::task::spawn_blocking(move || {
            // A client deadline or disconnect cannot release the read slot while WMI is running.
            let _slot = slot;
            read()
        });
        match timeout(REFRESH_DEADLINE, job).await {
            Ok(Ok(Ok(value))) => FirmwareResult::Ready(value.into()),
            Ok(Ok(Err(error))) if error.kind() == io::ErrorKind::WouldBlock => FirmwareResult::Busy,
            Ok(_) => FirmwareResult::Failed,
            Err(_) => FirmwareResult::TimedOut,
        }
    }

    async fn apply(
        &self,
        frame: &str,
        identity: &BuildIdentity,
        pipe: &NamedPipeServer,
    ) -> Outcome {
        let command = match decode_mutation(frame, identity) {
            Ok(command) => command,
            Err(outcome) => return outcome,
        };
        let Some(mutate) = self.mutate.clone() else {
            return Outcome::Denied;
        };
        if !can_write(pipe) {
            return Outcome::Denied;
        }
        let Ok(slot) = timeout(START_DEADLINE, self.firmware_slot.clone().lock_owned()).await
        else {
            return Outcome::Busy;
        };
        if !can_write(pipe) {
            return Outcome::Denied;
        }
        run_mutation(mutate, command, slot).await
    }
}

fn decode_mutation(frame: &str, identity: &BuildIdentity) -> Result<FirmwareCommand, Outcome> {
    let request = Request::decode(frame, identity)?;
    match Control::try_from(request.command)? {
        Control::Firmware(command) => Ok(command),
        _ => Err(Outcome::Invalid),
    }
}

async fn run_mutation(
    mutate: Mutation,
    command: FirmwareCommand,
    slot: tokio::sync::OwnedMutexGuard<()>,
) -> Outcome {
    let task = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        mutate(command)
    });
    match timeout(REFRESH_DEADLINE, task).await {
        Ok(Ok(outcome)) => outcome,
        _ => Outcome::Unknown,
    }
}

async fn handle(
    connection: NamedPipeServer,
    identity: Arc<BuildIdentity>,
    reads: Arc<MachineReads>,
) -> io::Result<()> {
    let mut reader = FramedRead::new(connection, FrameCodec(STATUS_FRAME_LIMIT));
    let input = bounded(next_frame(&mut reader)).await?;
    let writer = reader.get_mut();
    let pid = std::process::id();
    match input.as_str() {
        "PCM/1 PING" => {
            let frame = format!("PCM/1 PONG {} {} {pid}\n", identity.version, identity.build);
            bounded(writer.write_all(frame.as_bytes())).await
        }
        "PCM/1 PROFILE" => profile_reply(writer, &identity, reads.profile).await,
        request if request.starts_with('{') => {
            let outcome = reads.apply(request, &identity, writer).await;
            bounded(send_json(writer, reply_frame(&identity, outcome))).await
        }
        _ => firmware_reply(writer, &identity, &reads, &input).await,
    }
}

async fn profile_reply(
    writer: &mut NamedPipeServer,
    identity: &BuildIdentity,
    profile: fn() -> io::Result<DeviceProfile>,
) -> io::Result<()> {
    let pid = std::process::id();
    let observed = tokio::task::spawn_blocking(profile)
        .await
        .map_err(io::Error::other)?
        .ok()
        .map(WireProfile::from);
    bounded(send_json(
        writer,
        json!({
            "protocol": 1, "version": identity.version, "build": identity.build, "pid": pid,
            "profile": observed
        }),
    ))
    .await
}
async fn firmware_reply(
    writer: &mut NamedPipeServer,
    identity: &BuildIdentity,
    reads: &MachineReads,
    input: &str,
) -> io::Result<()> {
    let pid = std::process::id();
    let supplied = input
        .strip_prefix("PCM/1 FIRMWARE ")
        .ok_or_else(|| invalid("unknown machine diagnostics request"))?;
    let data = reads.firmware(supplied, identity).await;
    let writer_allowed = reads.mutate.is_some() && can_write(writer);
    bounded(send_json(
        writer,
        json!({
            "protocol": 1, "version": identity.version, "build": identity.build, "pid": pid,
            "data": data, "writer_allowed": writer_allowed
        }),
    ))
    .await
}

#[derive(Deserialize)]
struct ProfileReply {
    #[serde(flatten)]
    peer: ReplyIdentity,
    profile: Option<WireProfile>,
}

#[derive(Deserialize)]
struct ReplyIdentity {
    protocol: u8,
    #[serde(flatten)]
    identity: WireIdentity,
    pid: u32,
}

impl ReplyIdentity {
    fn verify(self, pid: NonZeroU32, expected: &BuildIdentity) -> io::Result<()> {
        if self.pid != pid.get()
            || self.protocol != 1
            || BuildIdentity::from(self.identity) != *expected
        {
            return Err(invalid("incompatible machine diagnostics reply"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct FirmwareReply {
    #[serde(flatten)]
    peer: ReplyIdentity,
    writer_allowed: bool,
    data: FirmwareResult,
}
