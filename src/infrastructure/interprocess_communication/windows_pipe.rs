use std::{
    ffi::{OsString, c_void},
    future::Future,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::{self, NonNull},
};

use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use tokio::task::JoinSet;
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_BUSY, HANDLE, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    System::{
        Pipes::GetNamedPipeServerProcessId,
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
};

pub async fn connect(endpoint: &str) -> io::Result<NamedPipeClient> {
    let pipe = connect_when_available(endpoint, |path| ClientOptions::new().open(path)).await?;
    let terminal_scoped = endpoint.starts_with("KobaProduction.PcManager.Session.");
    if terminal_scoped || endpoint.starts_with("KobaProduction.PcManager.Preferences.") {
        let expected = if endpoint.ends_with(".manager") {
            "pc-manager.exe"
        } else {
            "pc-manager-session.exe"
        };
        return tokio::task::spawn_blocking(move || {
            authenticate_user_pipe(&pipe, expected, terminal_scoped)?;
            Ok(pipe)
        })
        .await
        .map_err(io::Error::other)?;
    }
    Ok(pipe)
}

fn authenticate_user_pipe(
    pipe: &NamedPipeClient,
    expected: &str,
    terminal_scoped: bool,
) -> io::Result<()> {
    let (pid, process) = server_process(pipe)?;
    let terminal = crate::installed::user_session(pid)?;
    if terminal_scoped && terminal != crate::installed::current_session()? {
        return Err(denied());
    }
    verify_image(&process, expected)?;
    if user_sid(process.as_raw_handle())? != current_user_sid()? {
        return Err(denied());
    }
    Ok(())
}

pub(crate) fn verify_image(process: &OwnedHandle, expected: &str) -> io::Result<()> {
    let image = process_image(process)?;
    let installed = crate::installed::installation_root()?
        .join("bin")
        .join(expected);
    if std::fs::canonicalize(image)? != std::fs::canonicalize(installed)? {
        return Err(denied());
    }
    Ok(())
}

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "untrusted local pipe server",
    )
}

#[allow(unsafe_code)]
fn server_process(pipe: &NamedPipeClient) -> io::Result<(u32, OwnedHandle)> {
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &raw mut pid) } == 0 || pid == 0 {
        return Err(denied());
    }
    // Keep the process handle alive while verifying the installed image and token.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(denied());
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    Ok((pid, process))
}

#[allow(unsafe_code)]
fn process_image(process: &OwnedHandle) -> io::Result<PathBuf> {
    let mut image = vec![0_u16; 32_768];
    let mut length = u32::try_from(image.len()).map_err(io::Error::other)?;
    // The returned character count excludes the terminating NUL.
    if unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            0,
            image.as_mut_ptr(),
            &raw mut length,
        )
    } == 0
    {
        return Err(denied());
    }
    let path = image.get(..length as usize).ok_or_else(denied)?;
    Ok(PathBuf::from(OsString::from_wide(path)))
}

pub(crate) async fn connect_when_available(
    endpoint: &str,
    open: impl Fn(&str) -> io::Result<NamedPipeClient>,
) -> io::Result<NamedPipeClient> {
    let path = format!(r"\\.\pipe\{endpoint}");
    let deadline = tokio::time::Instant::now() + crate::START_DEADLINE;
    loop {
        match open(&path) {
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY.cast_signed()) => {
                wait_for_pipe(&path, deadline).await?;
            }
            other => return other,
        }
    }
}

async fn wait_for_pipe(path: &str, deadline: tokio::time::Instant) -> io::Result<()> {
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "local pipe remained busy",
        ));
    }
    let name = path.encode_utf16().chain([0]).collect::<Vec<_>>();
    tokio::task::spawn_blocking(move || available(&name, remaining))
        .await
        .map_err(io::Error::other)?
}

#[allow(unsafe_code)]
fn available(name: &[u16], remaining: std::time::Duration) -> io::Result<()> {
    let millis = u32::try_from(remaining.as_millis().max(1)).map_err(io::Error::other)?;
    // Let NPFS wait for a server instance. Keep the NUL-terminated name alive until it returns.
    let ready = unsafe { windows_sys::Win32::System::Pipes::WaitNamedPipeW(name.as_ptr(), millis) };
    if ready == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub struct UserPipeListener {
    path: String,
    dacl: Vec<u16>,
    waiting: NamedPipeServer,
}

impl UserPipeListener {
    pub fn bind(name: &str) -> io::Result<Self> {
        let user = current_user_sid()?;
        Self::bind_with_dacl(name, &format!("D:P(A;;GA;;;{user})"))
    }

    pub fn bind_machine_diagnostics(name: &str) -> io::Result<Self> {
        let owner = current_user_sid()?;
        // Interactive clients can read and write data without gaining the pipe-instance right.
        Self::bind_with_dacl(
            name,
            &format!("D:P(A;;GA;;;{owner})(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12008b;;;IU)"),
        )
    }

    fn bind_with_dacl(name: &str, descriptor: &str) -> io::Result<Self> {
        crate::validate_endpoint(name)?;
        let path = format!(r"\\.\pipe\{name}");
        let dacl: Vec<u16> = descriptor.encode_utf16().chain([0]).collect();
        let waiting = create_pipe(&path, &dacl, true)?;
        Ok(Self {
            path,
            dacl,
            waiting,
        })
    }

    pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        self.waiting.connect().await?;
        let next = create_pipe(&self.path, &self.dacl, false)?;
        Ok(std::mem::replace(&mut self.waiting, next))
    }

    pub async fn serve<F, Work>(mut self, peer_limit: usize, handler: F) -> io::Result<()>
    where
        F: Fn(NamedPipeServer) -> Work,
        Work: Future<Output = io::Result<()>> + Send + 'static,
    {
        let mut peers = JoinSet::new();
        loop {
            tokio::select! {
                connection = self.accept(), if peers.len() < peer_limit => {
                    peers.spawn(handler(connection?));
                }
                _ = peers.join_next(), if !peers.is_empty() => {}
            }
        }
    }
}

struct LocalAllocation(NonNull<c_void>);

impl Drop for LocalAllocation {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // Both Win32 conversion routines return an allocation owned by LocalFree.
        unsafe { LocalFree(self.0.as_ptr()) };
    }
}

#[allow(unsafe_code)]
pub(crate) fn current_user_sid() -> io::Result<String> {
    user_sid(unsafe { GetCurrentProcess() })
}

fn user_sid(process: HANDLE) -> io::Result<String> {
    let token = query_token(process)?;
    let size = token_user_length(&token)?;
    let mut storage = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    let user = token_user(&token, &mut storage)?;
    sid_string(user)
}

#[allow(unsafe_code)]
fn query_token(process: HANDLE) -> io::Result<OwnedHandle> {
    let mut token = ptr::null_mut();
    // The out parameter receives an owned handle on success.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

#[allow(unsafe_code)]
fn token_user_length(token: &OwnedHandle) -> io::Result<u32> {
    let mut length = 0;
    // A null buffer requests the required length without returning token contents.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            ptr::null_mut(),
            0,
            &raw mut length,
        )
    };
    if !(size_of::<TOKEN_USER>()..=4096).contains(&(length as usize)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid token user size",
        ));
    }
    Ok(length)
}

#[allow(unsafe_code)]
fn token_user<'a>(token: &OwnedHandle, storage: &'a mut [usize]) -> io::Result<&'a TOKEN_USER> {
    let size = u32::try_from(size_of_val(storage)).map_err(io::Error::other)?;
    let mut filled = 0;
    let buffer = storage.as_mut_ptr().cast();
    // Windows returns a TOKEN_USER followed by its SID in this aligned buffer.
    let handle = token.as_raw_handle();
    let success = unsafe { GetTokenInformation(handle, TokenUser, buffer, size, &raw mut filled) };
    if success == 0 {
        return Err(io::Error::last_os_error());
    }
    if filled > size || (filled as usize) < size_of::<TOKEN_USER>() {
        return Err(denied());
    }
    Ok(unsafe { &*storage.as_ptr().cast::<TOKEN_USER>() })
}

#[allow(unsafe_code)]
fn sid_string(user: &TOKEN_USER) -> io::Result<String> {
    let mut sid = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &raw mut sid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let allocation =
        LocalAllocation(NonNull::new(sid.cast()).ok_or_else(io::Error::last_os_error)?);
    // On success the API returns a NUL-terminated UTF-16 SID owned by allocation.
    let end = (0..256)
        .find(|offset| unsafe { *sid.add(*offset) == 0 })
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid SID string"))?;
    let result = String::from_utf16(unsafe { std::slice::from_raw_parts(sid, end) })
        .map_err(io::Error::other);
    drop(allocation);
    result
}

#[allow(unsafe_code)]
fn security_descriptor(dacl: &[u16]) -> io::Result<LocalAllocation> {
    let mut descriptor = ptr::null_mut();
    // dacl is a NUL-terminated SDDL string, built from the current token's SID.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            dacl.as_ptr(),
            SDDL_REVISION_1,
            &raw mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    NonNull::new(descriptor)
        .map(LocalAllocation)
        .ok_or_else(io::Error::last_os_error)
}

#[allow(unsafe_code)]
fn create_pipe(path: &str, dacl: &[u16], first: bool) -> io::Result<NamedPipeServer> {
    let descriptor = security_descriptor(dacl)?;
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).map_err(io::Error::other)?,
        lpSecurityDescriptor: descriptor.0.as_ptr(),
        bInheritHandle: 0,
    };
    // Win32 consumes the correctly sized attributes and descriptor during creation.
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(path, ptr::from_mut(&mut attributes).cast())
    }
}
