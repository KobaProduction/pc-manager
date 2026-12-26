use std::{
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    System::Threading::CreateMutexW,
};

#[allow(unsafe_code)]
pub(crate) fn single_instance(name: &str) -> io::Result<Option<OwnedHandle>> {
    let name: Vec<u16> = format!("Local\\{name}.Tray")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // The local namespace scopes the mutex to the current desktop session.
    let raw = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let mutex = unsafe { OwnedHandle::from_raw_handle(raw) };
    Ok((!existing).then_some(mutex))
}
