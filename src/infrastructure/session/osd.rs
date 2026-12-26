use std::{
    io, ptr,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTOPRIMARY, MonitorFromWindow},
    System::{
        Diagnostics::Debug::MessageBeep, LibraryLoader::GetModuleHandleW,
        Threading::GetCurrentThreadId,
    },
    UI::{
        HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
            SetThreadDpiAwarenessContext,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
            HTTRANSPARENT, KillTimer, MB_OK, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
            RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
            SetTimer, SetWindowPos, ShowWindow, TranslateMessage, WM_APP, WM_NCHITTEST, WM_QUIT,
            WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};

#[path = "osd/monitors.rs"]
mod monitors;
pub use monitors::monitors;
use monitors::{display_target, placement};

#[path = "osd/appearance.rs"]
mod appearance;
#[path = "osd/surface.rs"]
mod surface;

use crate::notices::Notice;
use appearance::Painter;

const DISPLAY: u32 = WM_APP + 3;
const HIDE_TIMER: usize = 1;

pub struct Presenter {
    mailbox: Arc<Mutex<Option<Notice>>>,
    thread_id: u32,
}

impl Presenter {
    pub fn start() -> io::Result<Self> {
        let mailbox = Arc::new(Mutex::new(None));
        let state = mailbox.clone();
        let (ready, result) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("koba-osd".into())
            .spawn(move || {
                run(&state, &ready);
            })?;
        let thread_id = result
            .recv_timeout(Duration::from_secs(3))
            .map_err(io::Error::other)??;
        Ok(Self { mailbox, thread_id })
    }

    pub fn present(&self, notice: Notice) {
        if let Ok(mut mailbox) = self.mailbox.lock() {
            *mailbox = Some(notice);
        }
        post(self.thread_id, DISPLAY);
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        post(self.thread_id, WM_QUIT);
    }
}

#[allow(unsafe_code)]
fn post(thread: u32, message: u32) {
    // The target is this presenter's owned message loop.
    unsafe { PostThreadMessageW(thread, message, 0, 0) };
}

#[allow(unsafe_code)]
fn run(state: &Mutex<Option<Notice>>, ready: &mpsc::SyncSender<io::Result<u32>>) {
    let (window, painter) = match setup() {
        Ok(resources) => resources,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let mut message = MSG::default();
    // Ensure the queue exists before publishing the native thread ID.
    unsafe { PeekMessageW(&raw mut message, ptr::null_mut(), 0, 0, PM_NOREMOVE) };
    if ready.send(Ok(unsafe { GetCurrentThreadId() })).is_ok() {
        pump(window, &painter, state);
    }
    unsafe { DestroyWindow(window) };
}

#[allow(unsafe_code)]
fn pump(window: HWND, painter: &Painter, state: &Mutex<Option<Notice>>) {
    let mut message = MSG::default();
    while unsafe { GetMessageW(&raw mut message, ptr::null_mut(), 0, 0) } > 0 {
        if message.message == DISPLAY {
            let notice = state.lock().ok().and_then(|mut current| current.take());
            if let Some(notice) = notice {
                display_notice(window, painter, &notice);
            }
        } else {
            unsafe {
                TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            }
        }
    }
}

#[allow(unsafe_code)]
fn display_notice(window: HWND, painter: &Painter, notice: &Notice) {
    if notice.visible
        && let Err(error) = show(window, painter, notice)
    {
        eprintln!("Koba on-screen notification: {error}");
    }
    if notice.sound {
        unsafe { MessageBeep(MB_OK) };
    }
}

#[allow(unsafe_code)]
fn setup() -> io::Result<(HWND, Painter)> {
    // Only the OSD thread uses per-monitor physical coordinates.
    if unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.is_null()
    {
        return Err(io::Error::last_os_error());
    }
    let painter = Painter::new().map_err(io::Error::other)?;
    let window = create_hidden_window(&register_class()?);
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok((window, painter))
}

#[allow(unsafe_code)]
fn register_class() -> io::Result<WNDCLASSW> {
    let properties = WNDCLASSW {
        hInstance: unsafe { GetModuleHandleW(ptr::null()) },
        lpfnWndProc: Some(procedure),
        lpszClassName: windows_sys::w!("PCManagerOsd"),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&raw const properties) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(properties)
}

/// The compositor receives the complete first frame before the show call.
#[allow(unsafe_code)]
fn create_hidden_window(class: &WNDCLASSW) -> HWND {
    unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED,
            class.lpszClassName,
            class.lpszClassName,
            WS_POPUP,
            0,
            0,
            1,
            1,
            ptr::null_mut(),
            ptr::null_mut(),
            class.hInstance,
            ptr::null(),
        )
    }
}

fn show(window: HWND, painter: &Painter, notice: &Notice) -> io::Result<()> {
    let (monitor, area) = display_target(window, notice.monitor)
        .ok_or_else(|| io::Error::other("no display for notification"))?;
    move_to_monitor(window, monitor, area)?;
    let dpi = window_dpi(window)?;
    let padding = (18 * i32::from(dpi) + 48) / 96;
    let frame = painter.draw(
        &notice.items,
        dpi,
        (area.right - area.left - 2 * padding).max(1),
    )?;
    frame.present(
        window,
        placement(area, notice.position, frame.size, padding),
    )?;
    reveal(window)
}

#[allow(unsafe_code)]
fn move_to_monitor(window: HWND, monitor: HMONITOR, area: RECT) -> io::Result<()> {
    if unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY) } == monitor {
        return Ok(());
    }
    // Move the hidden window before querying the destination DPI.
    let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE;
    let moved = unsafe {
        ShowWindow(window, SW_HIDE);
        SetWindowPos(window, ptr::null_mut(), area.left, area.top, 0, 0, flags)
    };
    if moved == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[allow(unsafe_code)]
fn window_dpi(window: HWND) -> io::Result<u16> {
    let dpi = unsafe { GetDpiForWindow(window) };
    if dpi == 0 {
        return Err(io::Error::last_os_error());
    }
    u16::try_from(dpi).map_err(io::Error::other)
}

#[allow(unsafe_code)]
fn reveal(window: HWND) -> io::Result<()> {
    unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
    if unsafe { SetTimer(window, HIDE_TIMER, 1_500, None) } == 0 {
        let error = io::Error::last_os_error();
        unsafe { ShowWindow(window, SW_HIDE) };
        return Err(error);
    }
    Ok(())
}

#[allow(unsafe_code)]
unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
        WM_TIMER if wparam == HIDE_TIMER => {
            unsafe {
                KillTimer(window, HIDE_TIMER);
                ShowWindow(window, SW_HIDE);
            }
            return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}
