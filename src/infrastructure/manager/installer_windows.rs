use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

pub(crate) fn open_verified(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).share_mode(FILE_SHARE_READ);
    options.open(path)
}

use std::{
    fs::File,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
    UI::{
        Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

pub(crate) fn launch_installer(path: &Path, verified: File) -> io::Result<()> {
    let executable = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let runas = "runas".encode_utf16().chain([0]).collect::<Vec<_>>();
    // Keep the verified file locked through elevated process creation.
    let process = start_elevated(&executable, &runas)?;
    drop(verified);
    wait_for_installer(&process)
}

#[allow(unsafe_code)]
fn start_elevated(executable: &[u16], runas: &[u16]) -> io::Result<OwnedHandle> {
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(size_of::<SHELLEXECUTEINFOW>()).map_err(io::Error::other)?,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: runas.as_ptr(),
        lpFile: executable.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&raw mut launch) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if launch.hProcess.is_null() {
        return Err(io::Error::other("installer process handle is unavailable"));
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(launch.hProcess) })
}

#[allow(unsafe_code)]
fn wait_for_installer(process: &OwnedHandle) -> io::Result<()> {
    if unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error());
    }
    let mut exit = 0;
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &raw mut exit) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if exit == 0 {
        Ok(())
    } else {
        Err(io::Error::other("the Windows installer did not complete"))
    }
}
