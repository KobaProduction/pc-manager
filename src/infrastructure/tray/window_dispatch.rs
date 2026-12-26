use std::{io, ptr};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::{
    HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
    WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, FindWindowW, GetMessageW, MSG, PostMessageW,
        RegisterClassW, RegisterWindowMessageW, TranslateMessage, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    },
};

#[allow(unsafe_code)]
pub(crate) fn post_to_window(class: &str, message: u32) -> io::Result<()> {
    let name: Vec<u16> = class.encode_utf16().chain(std::iter::once(0)).collect();
    let window = unsafe { FindWindowW(name.as_ptr(), ptr::null()) };
    if window.is_null() || unsafe { PostMessageW(window, message, 0, 0) } == 0 {
        return Err(io::Error::other(
            "the tray window could not receive the dashboard request",
        ));
    }
    Ok(())
}

#[allow(unsafe_code)]
pub(crate) fn enable_per_monitor_coordinates() {
    // The Shell anchor and the Manager window need the same physical coordinate space.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

#[allow(unsafe_code)]
pub(crate) fn taskbar_message() -> io::Result<u32> {
    let name: Vec<u16> = "TaskbarCreated"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // Explorer broadcasts this registered Windows message after a restart.
    let message = unsafe { RegisterWindowMessageW(name.as_ptr()) };
    if message == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(message)
    }
}

type WindowProcedure = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;
#[allow(unsafe_code)]
fn register(
    name: &[u16],
    procedure: WindowProcedure,
) -> io::Result<windows_sys::Win32::Foundation::HINSTANCE> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let instance = unsafe { GetModuleHandleW(ptr::null()) };
    let registration = WNDCLASSW {
        hInstance: instance,
        lpfnWndProc: Some(procedure),
        lpszClassName: name.as_ptr(),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&raw const registration) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(instance)
}
#[allow(unsafe_code)]
pub(crate) fn create_window(
    class: &str,
    procedure: WindowProcedure,
    state: *const core::ffi::c_void,
) -> io::Result<HWND> {
    let name: Vec<u16> = class.encode_utf16().chain(std::iter::once(0)).collect();
    let instance = register(&name, procedure)?;
    open(&name, instance, state)
}

#[allow(unsafe_code)]
fn open(
    name: &[u16],
    instance: windows_sys::Win32::Foundation::HINSTANCE,
    state: *const core::ffi::c_void,
) -> io::Result<HWND> {
    let window = unsafe {
        CreateWindowExW(
            0,
            name.as_ptr(),
            name.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            state,
        )
    };
    checked_window(window)
}

fn checked_window(window: HWND) -> io::Result<HWND> {
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(window)
}

#[allow(unsafe_code)]
pub(crate) fn message_loop() -> io::Result<()> {
    let mut message = MSG::default();
    loop {
        match unsafe { GetMessageW(&raw mut message, ptr::null_mut(), 0, 0) } {
            0 => return Ok(()),
            -1 => return Err(io::Error::last_os_error()),
            _ => unsafe {
                TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            },
        }
    }
}
