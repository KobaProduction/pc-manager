use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use tokio::net::windows::named_pipe::NamedPipeServer;
use windows_sys::Win32::System::{
    Pipes::{GetNamedPipeClientProcessId, GetNamedPipeClientSessionId},
    RemoteDesktop::WTSGetActiveConsoleSessionId,
    Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
};

pub(super) fn can_write(pipe: &NamedPipeServer) -> bool {
    active_console(pipe) && trusted_machine_writer(pipe)
}
#[allow(unsafe_code)]
fn trusted_machine_writer(pipe: &NamedPipeServer) -> bool {
    let mut pid = 0;
    if unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &raw mut pid) } == 0 || pid == 0 {
        return false;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    crate::windows_pipe::verify_image(&process, "pc-manager-session.exe").is_ok()
}
#[allow(unsafe_code)]
fn active_console(pipe: &NamedPipeServer) -> bool {
    // Both session identities come from Windows, independent of any frame fields.
    unsafe {
        let mut client = u32::MAX;
        let console = WTSGetActiveConsoleSessionId();
        console != u32::MAX
            && GetNamedPipeClientSessionId(pipe.as_raw_handle(), &raw mut client) != 0
            && client == console
    }
}
