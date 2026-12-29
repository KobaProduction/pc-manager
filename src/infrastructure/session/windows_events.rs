use std::{
    io, ptr,
    sync::{Arc, Condvar, Mutex, mpsc},
    thread,
    time::Duration,
};

use domain::shortcuts::{Chord, exact_chord};
use tokio::sync::{mpsc as async_channel, watch};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{
        Input::KeyboardAndMouse::{
            MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
        },
        WindowsAndMessaging::{
            CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
            GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, MSG, PostQuitMessage,
            PostThreadMessageW, RegisterClassW, SetWindowLongPtrW, TranslateMessage, WM_CLOSE,
            WM_DESTROY, WM_DISPLAYCHANGE, WM_ENDSESSION, WM_HOTKEY, WM_NCCREATE,
            WM_QUERYENDSESSION, WM_QUIT, WNDCLASSW, WS_OVERLAPPEDWINDOW,
        },
    },
};

// WM_DISPLAYCHANGE is delivered to the existing session window. Coalesce bursts per subscriber.
static LAYOUT: std::sync::LazyLock<watch::Sender<()>> =
    std::sync::LazyLock::new(|| watch::channel(()).0);
pub(crate) fn display_changes() -> watch::Receiver<()> {
    LAYOUT.subscribe()
}

type Flush = Arc<(Mutex<bool>, Condvar)>;
type MicrophoneKey = (Chord, async_channel::Sender<()>);
const MICROPHONE_KEY: i32 = 0x5242;

pub struct Host {
    thread: u32,
    flush: Flush,
    shutting_down: watch::Receiver<bool>,
}

impl Host {
    pub fn start(
        invalidate: async_channel::Sender<()>,
        microphone: Option<MicrophoneKey>,
    ) -> io::Result<Self> {
        let flush = Arc::new((Mutex::new(false), Condvar::new()));
        let (stop, shutting_down) = watch::channel(false);
        let signals = Signals {
            flush: flush.clone(),
            stop,
            invalidate,
            microphone,
        };
        let thread = spawn(signals)?;
        Ok(Self {
            thread,
            flush,
            shutting_down,
        })
    }

    pub async fn shutdown(&mut self) -> io::Result<()> {
        self.shutting_down
            .wait_for(|requested| *requested)
            .await
            .map_err(io::Error::other)?;
        Ok(())
    }
}

impl Drop for Host {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        let (completed, wake) = &*self.flush;
        if let Ok(mut completed) = completed.lock() {
            *completed = true;
            wake.notify_all();
        }
        // The thread ID comes from the owned hidden window's message loop.
        unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
    }
}
fn spawn(signals: Signals) -> io::Result<u32> {
    let (ready, result) = mpsc::sync_channel(0);
    thread::Builder::new()
        .name("pc-manager-session-windows-events".into())
        .spawn(move || {
            run(&signals, &ready);
        })?;
    result
        .recv_timeout(Duration::from_secs(3))
        .map_err(io::Error::other)?
}

struct Signals {
    flush: Flush,
    stop: watch::Sender<bool>,
    invalidate: async_channel::Sender<()>,
    microphone: Option<MicrophoneKey>,
}

#[allow(unsafe_code)]
fn run(signals: &Signals, ready: &mpsc::SyncSender<io::Result<u32>>) {
    let window = match window(signals) {
        Ok(window) => window,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    if ready.send(Ok(unsafe { GetCurrentThreadId() })).is_ok() {
        listen(window, signals);
    }
    unsafe { DestroyWindow(window) };
}

#[allow(unsafe_code)]
fn listen(window: HWND, signals: &Signals) {
    let registered = signals
        .microphone
        .as_ref()
        .is_some_and(|(chord, _)| register(window, *chord));
    let mut message = MSG::default();
    while unsafe { GetMessageW(&raw mut message, ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&raw const message);
            DispatchMessageW(&raw const message);
        }
    }
    if registered {
        unsafe { UnregisterHotKey(window, MICROPHONE_KEY) };
    }
}

#[allow(unsafe_code)]
fn register(window: HWND, chord: Chord) -> bool {
    let mut modifiers = MOD_NOREPEAT;
    for (enabled, value) in [
        (chord.control, MOD_CONTROL),
        (chord.alt, MOD_ALT),
        (chord.shift, MOD_SHIFT),
    ] {
        if enabled {
            modifiers |= value;
        }
    }
    let Some(key) = chord.letter else {
        return false;
    };
    // The hotkey belongs to the resident window and cannot be triggered with extra held keys.
    unsafe { RegisterHotKey(window, MICROPHONE_KEY, modifiers, u32::from(key)) != 0 }
}

#[allow(unsafe_code)]
fn window(signals: &Signals) -> io::Result<HWND> {
    let registration = WNDCLASSW {
        hInstance: unsafe { GetModuleHandleW(ptr::null()) },
        lpfnWndProc: Some(procedure),
        lpszClassName: windows_sys::w!("PCManagerResidentSession"),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&raw const registration) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let window = create_window(&registration, signals);
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(window)
}

// The signals outlive the window, which is destroyed on this same thread.
#[allow(unsafe_code)]
fn create_window(class: &WNDCLASSW, signals: &Signals) -> HWND {
    unsafe {
        CreateWindowExW(
            0,
            class.lpszClassName,
            class.lpszClassName,
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            class.hInstance,
            ptr::from_ref(signals).cast(),
        )
    }
}

#[allow(unsafe_code)]
unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let creation = unsafe { &*(lparam as *const CREATESTRUCTW) };
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, creation.lpCreateParams as isize) };
    }
    if message == WM_QUERYENDSESSION {
        return 1;
    }
    if message == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *const Signals;
    if let Some(state) = unsafe { state.as_ref() }
        && state.handled(message, wparam)
    {
        return 0;
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

impl Signals {
    fn handled(&self, message: u32, wparam: WPARAM) -> bool {
        match message {
            WM_CLOSE => self.request_stop(),
            WM_ENDSESSION if wparam != 0 => self.request_stop(),
            WM_DISPLAYCHANGE => {
                LAYOUT.send_replace(());
                let _ = self.invalidate.try_send(());
                return false;
            }
            WM_HOTKEY if i32::try_from(wparam) == Ok(MICROPHONE_KEY) => {
                return self.microphone_key();
            }
            _ => return false,
        }
        true
    }

    fn request_stop(&self) {
        self.stop.send_replace(true);
        let (completed, wake) = &*self.flush;
        if let Ok(completed) = completed.lock() {
            let _ =
                wake.wait_timeout_while(completed, Duration::from_secs(4), |completed| !*completed);
        }
    }

    fn microphone_key(&self) -> bool {
        if let Some((chord, events)) = &self.microphone
            && exact_chord(*chord, crate::vendor_input::capture(), true)
        {
            let _ = events.try_send(());
            return true;
        }
        false
    }
}
