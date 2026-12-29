use crate::tray_icon::{Icon, icon_bounds};
use crate::{
    labels::{self, MenuLabels},
    popup_menu::{self, Items, Selection},
    windows_restart::RESTART_FINISHED,
};
use domain::RuntimeHealth;
use interprocess_communication::{
    Observer, ViewState, installed::InstalledRuntime, preferences::PreferenceObserver,
};
use std::{cell::Cell, io, path::PathBuf, ptr};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    UI::{
        Shell::{NIN_SELECT, NINF_KEY},
        WindowsAndMessaging::{
            CREATESTRUCTW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW,
            PostMessageW, PostQuitMessage, SetWindowLongPtrW, WM_APP, WM_CLOSE, WM_CONTEXTMENU,
            WM_DESTROY, WM_ENDSESSION, WM_LBUTTONUP, WM_NCCREATE, WM_QUERYENDSESSION, WM_RBUTTONUP,
        },
    },
};

use crate::windows_dashboard::{Host as DashboardHost, Intent};
#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;

const TRAY_EVENT: u32 = WM_APP + 1;
const SHOW_DASHBOARD: u32 = WM_APP + 2;
const ICON_ID: u32 = 1;
const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
const TRAY_CLASS: &str = "PCManagerTray";

pub fn run(show_dashboard: bool) -> io::Result<()> {
    crate::window_dispatch::enable_per_monitor_coordinates();
    let runtime = InstalledRuntime::locate()?;
    let Some(_instance) = crate::instance_lock::single_instance(&runtime.session_endpoint)? else {
        if show_dashboard {
            notify_dashboard()?;
        }
        return Ok(());
    };
    State::new(&runtime)?.run_window(show_dashboard)
}

struct State {
    manager: PathBuf,
    icon: Icon,
    taskbar_created: u32,
    packed_events: Cell<bool>,
    dashboard: DashboardHost,
    preferences: Option<PreferenceObserver>,
    health: Option<Observer>,
    restarting: Cell<bool>,
    russian_system: bool,
}

impl State {
    fn run_window(&self, show_dashboard: bool) -> io::Result<()> {
        let window = create_window(self)?;
        // At sign-in the notification area may still be starting. Keep the top-level
        // window alive so Explorer's TaskbarCreated broadcast can register the icon.
        self.add_icon(window);
        if show_dashboard {
            self.dashboard
                .request(Intent::Show(icon_bounds(window, None)));
        }
        let completion = message_loop();
        destroy(window);
        completion
    }
    fn preferences(runtime: &InstalledRuntime) -> Option<PreferenceObserver> {
        runtime.preferences().ok()?.observe(|| {}).ok()
    }
    fn new(runtime: &InstalledRuntime) -> io::Result<Self> {
        let manager = runtime.bin.join("pc-manager.exe");
        let preferences = Self::preferences(runtime);
        let health = runtime
            .session()
            .ok()
            .and_then(|session| session.observe(|| {}).ok());
        Ok(Self {
            dashboard: DashboardHost::start(manager.clone())?,
            manager,
            icon: Icon::load(&runtime.bin.join("app-icon.ico"))?,
            taskbar_created: crate::window_dispatch::taskbar_message()?,
            packed_events: Cell::new(false),
            preferences,
            health,
            restarting: Cell::new(false),
            russian_system: labels::russian_system(),
        })
    }

    fn add_icon(&self, window: HWND) {
        self.packed_events.set(crate::tray_icon::add(
            window,
            &self.icon,
            TRAY_EVENT,
            "Koba PC Manager",
        ));
    }

    fn open_manager(&self) {
        let _ = crate::process_launch::launch_manager(&self.manager);
    }

    fn russian(&self) -> bool {
        labels::russian(self.preferences.as_ref(), self.russian_system)
    }

    #[allow(unsafe_code)]
    fn show_menu(&self, window: HWND, cursor: POINT) {
        let titles = MenuLabels::new(self.russian());
        let items = Items {
            open: titles.open,
            restart: titles.restart,
            quit: titles.quit,
            status: self.status_label(),
        };
        match popup_menu::show(window, cursor, &items, self.restarting.get()) {
            Some(Selection::Open) => self.open_manager(),
            Some(Selection::Restart) => self.restart_background(window),
            Some(Selection::Quit) => {
                unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
            }
            None => {}
        }
    }

    fn status_label(&self) -> &'static str {
        let labels = match self.health.as_ref().map(Observer::current) {
            Some(ViewState::Observing {
                health: RuntimeHealth::Ready,
                snapshot,
                ..
            }) => snapshot.firmware_issue().map_or_else(
                || status_labels(Some(RuntimeHealth::Ready)),
                crate::firmware_status::labels,
            ),
            Some(ViewState::Observing { health, .. }) => status_labels(Some(health)),
            Some(ViewState::Offline(RuntimeHealth::VersionMismatch)) => {
                status_labels(Some(RuntimeHealth::VersionMismatch))
            }
            _ => status_labels(None),
        };
        if self.russian() { labels.1 } else { labels.0 }
    }

    fn restart_background(&self, window: HWND) {
        if !self.restarting.replace(true)
            && crate::windows_restart::request(
                window,
                self.manager.with_file_name("pc-manager-maintenance.exe"),
            )
            .is_err()
        {
            self.restart_finished(window, false);
        }
    }

    fn restart_finished(&self, window: HWND, succeeded: bool) {
        self.restarting.set(false);
        if !succeeded {
            crate::windows_restart::report_failure(window, self.russian());
        }
    }
    fn dispatch(&self, window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        match message {
            SHOW_DASHBOARD => self
                .dashboard
                .request(Intent::Show(icon_bounds(window, None))),
            RESTART_FINISHED => self.restart_finished(window, wparam != 0),
            TRAY_EVENT => self.gesture(window, wparam, lparam),
            event if event == self.taskbar_created => self.add_icon(window),
            _ => return false,
        }
        true
    }

    fn gesture(&self, window: HWND, wparam: WPARAM, lparam: LPARAM) {
        let packed = self.packed_events.get();
        let Some(action) = tray_action(packed, wparam, lparam) else {
            return;
        };
        let position = packed.then(|| message_point(wparam));
        match action {
            TrayAction::Dashboard => {
                self.dashboard
                    .request(Intent::Toggle(icon_bounds(window, position)));
            }
            TrayAction::Menu => {
                self.dashboard.request(Intent::Hide);
                let [x, y, ..] = icon_bounds(window, position);
                self.show_menu(window, position.unwrap_or(POINT { x, y }));
            }
        }
    }
}

fn status_labels(health: Option<RuntimeHealth>) -> (&'static str, &'static str) {
    match health {
        Some(RuntimeHealth::Ready) => {
            ("Background components ready", "Фоновые компоненты работают")
        }
        Some(RuntimeHealth::CoreUnavailable) => (
            "PC Manager service unavailable. Charge limit not monitored.",
            "Служба PC Manager недоступна. Порог заряда не контролируется.",
        ),
        Some(RuntimeHealth::VersionMismatch) => {
            ("Incompatible components", "Несовместимые компоненты")
        }
        _ => (
            "Background session unavailable",
            "Фоновая сессия недоступна",
        ),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TrayAction {
    Dashboard,
    Menu,
}

fn tray_action(packed: bool, wparam: WPARAM, lparam: LPARAM) -> Option<TrayAction> {
    let event = u32::try_from(lparam).ok()?;
    if packed {
        if event >> 16 != ICON_ID {
            return None;
        }
        return match event & 0xffff {
            NIN_SELECT | KEY_SELECT => Some(TrayAction::Dashboard),
            WM_CONTEXTMENU => Some(TrayAction::Menu),
            _ => None,
        };
    }
    match (u32::try_from(wparam).ok()?, event) {
        (ICON_ID, WM_LBUTTONUP) => Some(TrayAction::Dashboard),
        (ICON_ID, WM_RBUTTONUP) => Some(TrayAction::Menu),
        _ => None,
    }
}

fn message_point(wparam: WPARAM) -> POINT {
    let [a, b, c, d, ..] = wparam.to_le_bytes();
    POINT {
        x: i32::from(i16::from_le_bytes([a, b])),
        y: i32::from(i16::from_le_bytes([c, d])),
    }
}

fn notify_dashboard() -> io::Result<()> {
    crate::window_dispatch::post_to_window(TRAY_CLASS, SHOW_DASHBOARD)
}

#[allow(unsafe_code)]
fn destroy(window: HWND) {
    // Both calls apply only to this process's tray window and icon.
    unsafe {
        crate::tray_icon::remove(window);
        DestroyWindow(window);
    }
}

fn create_window(state: &State) -> io::Result<HWND> {
    crate::window_dispatch::create_window(TRAY_CLASS, procedure, ptr::from_ref(state).cast())
}

fn message_loop() -> io::Result<()> {
    crate::window_dispatch::message_loop()
}

#[allow(unsafe_code)]
unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        // Windows passes the CREATESTRUCTW containing the State pointer registered above.
        let setup = unsafe { &*(lparam as *const CREATESTRUCTW) };
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, setup.lpCreateParams as isize) };
    }
    if let Some(result) = lifecycle(window, message, wparam) {
        return result;
    }
    let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *const State;
    // State is present after WM_NCCREATE and remains valid until create_window's owner exits.
    if let Some(state) = unsafe { state.as_ref() }
        && state.dispatch(window, message, wparam, lparam)
    {
        return 0;
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[allow(unsafe_code)]
fn lifecycle(window: HWND, message: u32, wparam: WPARAM) -> Option<LRESULT> {
    if message == WM_DESTROY {
        unsafe {
            crate::tray_icon::remove(window);
            PostQuitMessage(0);
        }
        return Some(0);
    }
    if message == WM_QUERYENDSESSION {
        return Some(1);
    }
    if message == WM_ENDSESSION && wparam != 0 {
        unsafe { PostQuitMessage(0) };
        return Some(0);
    }
    None
}
