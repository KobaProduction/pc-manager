use super::*;
use crate::process_launch::NO_CONSOLE;
use std::{os::windows::process::CommandExt, path::Path, process::Command, time::Instant};
use windows_sys::Win32::{
    Foundation::RECT,
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            DispatchMessageW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, MSG,
            PM_REMOVE, PeekMessageW, SendMessageW,
        },
    },
};

// Run the Win32 integration case on a private desktop with the staged Manager binary.
#[test]
#[ignore = "requires a staged Manager and tray on a private Windows desktop"]
fn native_callback_opens_and_closes_the_popup() -> io::Result<()> {
    crate::window_dispatch::enable_per_monitor_coordinates();
    let manager: PathBuf = std::env::var_os("KOBA_TEST_MANAGER")
        .ok_or_else(|| io::Error::other("missing staged Manager"))?
        .into();
    let bin = manager.parent().expect("staged Manager directory");
    let tray = bin.join("pc-manager-tray.exe");
    let runtime = InstalledRuntime::at(bin.to_owned())?;
    let _instance = crate::instance_lock::single_instance(&runtime.session_endpoint)?;
    let state = test_state(manager)?;
    let window = create_window(&state)?;
    let result = exercise_popup(window, &state, &tray);
    let id = state.dashboard.pid();
    destroy(window);
    drop(state);
    result?;
    wait(|| popup_window(id).is_null())
}

fn test_state(manager: PathBuf) -> io::Result<State> {
    Ok(State {
        dashboard: DashboardHost::start(manager.clone())?,
        manager,
        icon: Icon(ptr::null_mut()),
        taskbar_created: crate::window_dispatch::taskbar_message()?,
        packed_events: Cell::new(true),
        preferences: None,
        health: None,
        restarting: Cell::new(false),
        russian_system: false,
    })
}

fn exercise_popup(window: HWND, state: &State, tray: &Path) -> io::Result<()> {
    let (id, popup) = warm_popup(state)?;
    let start = Instant::now();
    activate_background(window, tray)?;
    wait(|| presented(popup))?;
    eprintln!(
        "Background activation of the warm popup: {} ms",
        start.elapsed().as_millis()
    );
    click(window);
    wait(|| !presented(popup))?;
    let reopen = Instant::now();
    click(window);
    wait(|| presented(popup))?;
    eprintln!("Warm reopen: {} ms", reopen.elapsed().as_millis());
    assert_eq!(state.dashboard.pid(), id);
    assert_eq!(popup_window(id), popup);
    monitor_test(window, popup, id)
}

#[allow(unsafe_code)]
fn warm_popup(state: &State) -> io::Result<(u32, HWND)> {
    let mut id = 0;
    wait(|| {
        id = state.dashboard.pid();
        id != 0 && unsafe { IsWindowVisible(popup_window(id)) != 0 }
    })?;
    let popup = popup_window(id);
    assert!(
        !presented(popup),
        "warm popup must be hidden before activation"
    );
    Ok((id, popup))
}

fn activate_background(window: HWND, tray: &Path) -> io::Result<()> {
    let status = Command::new(tray)
        .arg("--open-dashboard")
        .creation_flags(NO_CONSOLE)
        .status()?;
    assert!(status.success(), "background tray request failed: {status}");
    dispatch_background(window);
    Ok(())
}

#[allow(unsafe_code)]
fn dispatch_background(window: HWND) {
    let mut message = MSG::default();
    let delivered = unsafe {
        PeekMessageW(
            &raw mut message,
            window,
            SHOW_DASHBOARD,
            SHOW_DASHBOARD,
            PM_REMOVE,
        )
    };
    assert_ne!(
        delivered, 0,
        "the running tray did not receive the background request"
    );
    unsafe { DispatchMessageW(&raw const message) };
}

fn anchor(x: i32, y: i32) -> WPARAM {
    let x = i16::try_from(x).unwrap().cast_unsigned();
    let y = i16::try_from(y).unwrap().cast_unsigned();
    usize::from(y) << 16 | usize::from(x)
}

fn packet(event: u32) -> LPARAM {
    LPARAM::try_from((ICON_ID << 16) | event).unwrap()
}

#[allow(unsafe_code)]
fn activate(window: HWND, x: i32, y: i32) {
    unsafe { SendMessageW(window, TRAY_EVENT, anchor(x, y), packet(NIN_SELECT)) };
}
fn click(window: HWND) {
    activate(window, 1100, 980);
}

fn monitor_target(other_monitor: &str) -> io::Result<(POINT, u32)> {
    let values = other_monitor
        .split(',')
        .map(str::parse)
        .collect::<Result<Vec<i32>, _>>()
        .map_err(io::Error::other)?;
    let [x, y, dpi] = values[..] else {
        return Err(io::Error::other("expected KOBA_TEST_TRAY_MONITOR=x,y,dpi"));
    };
    Ok((
        POINT { x, y },
        u32::try_from(dpi).map_err(io::Error::other)?,
    ))
}

#[allow(unsafe_code)]
fn monitor_test(window: HWND, popup: HWND, id: u32) -> io::Result<()> {
    let Ok(other) = std::env::var("KOBA_TEST_TRAY_MONITOR") else {
        return Ok(());
    };
    let (point, dpi) = monitor_target(&other)?;
    let home_dpi = unsafe { GetDpiForWindow(popup) };
    click(window);
    wait(|| !presented(popup))?;
    activate(window, point.x, point.y);
    wait(|| presented(popup))?;
    assert_popup_fits(popup, point, dpi)?;
    assert_eq!(popup_window(id), popup);
    click(window);
    wait(|| !presented(popup))?;
    click(window);
    wait(|| presented(popup))?;
    assert_popup_fits(popup, POINT { x: 1100, y: 980 }, home_dpi)?;
    Ok(())
}

#[allow(unsafe_code)]
fn work_area(anchor: POINT) -> io::Result<RECT> {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
    };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap(),
        ..Default::default()
    };
    let monitor = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONULL) };
    if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &raw mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.rcWork)
}

#[allow(unsafe_code)]
fn geometry(window: HWND, anchor: POINT) -> io::Result<(RECT, RECT)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(window, &raw mut rect) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((work_area(anchor)?, rect))
}

#[allow(unsafe_code)]
fn assert_popup_fits(window: HWND, anchor: POINT, dpi: u32) -> io::Result<()> {
    let (work, rect) = geometry(window, anchor)?;
    let actual = unsafe { GetDpiForWindow(window) };
    let width = i32::try_from(420 * u64::from(dpi) / 96).map_err(io::Error::other)?;
    let expected_width = width.min(work.right - work.left);
    assert_eq!(actual, dpi, "popup presented on the wrong DPI");
    assert_eq!(
        rect.right - rect.left,
        expected_width,
        "popup rendered with the old monitor's size"
    );
    assert!(
        rect.left >= work.left
            && rect.top >= work.top
            && rect.right <= work.right
            && rect.bottom <= work.bottom,
        "popup overflows the target work area"
    );
    Ok(())
}

fn wait(mut predicate: impl FnMut() -> bool) -> io::Result<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !predicate() {
        if std::time::Instant::now() >= deadline {
            return Err(io::Error::other(
                "dashboard did not reach the expected native state",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    Ok(())
}

#[allow(unsafe_code)]
fn presented(window: HWND) -> bool {
    use windows_sys::Win32::{
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        UI::WindowsAndMessaging::IsWindowVisible,
    };
    let mut cloak = 0_u32;
    unsafe {
        IsWindowVisible(window) != 0
            && (DwmGetWindowAttribute(
                window,
                DWMWA_CLOAKED as u32,
                ptr::from_mut(&mut cloak).cast(),
                u32::try_from(size_of::<u32>()).unwrap(),
            ) < 0
                || cloak == 0)
    }
}

#[allow(unsafe_code)]
unsafe extern "system" fn find(window: HWND, data: LPARAM) -> i32 {
    let (pid, found) = unsafe { &mut *(data as *mut (u32, HWND)) };
    let mut owner = 0;
    let mut title = [0_u16; 64];
    unsafe { GetWindowThreadProcessId(window, &raw mut owner) };
    if *pid == owner {
        let length = unsafe { GetWindowTextW(window, title.as_mut_ptr(), 64) };
        if let Ok(n) = usize::try_from(length)
            && String::from_utf16_lossy(&title[..n]) == "Koba PC Manager"
        {
            *found = window;
            return 0;
        }
    }
    1
}

#[allow(unsafe_code)]
fn popup_window(pid: u32) -> HWND {
    use windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows;
    let mut search = (pid, ptr::null_mut());
    unsafe { EnumWindows(Some(find), ptr::from_mut(&mut search) as LPARAM) };
    search.1
}

#[test]
fn negative_monitor_coordinates_are_signed() {
    let point = message_point(anchor(-1920, -30));
    assert_eq!((point.x, point.y), (-1920, -30));
}

#[test]
fn tray_v4_uses_select_for_clicks_and_keyboard_without_double_toggle() {
    for event in [NIN_SELECT, KEY_SELECT] {
        assert_eq!(
            tray_action(true, 0, packet(event)),
            Some(TrayAction::Dashboard)
        );
    }
    let menu = tray_action(true, 0, packet(WM_CONTEXTMENU));
    assert_eq!(menu, Some(TrayAction::Menu));
    assert_eq!(tray_action(true, 0, packet(WM_LBUTTONUP)), None);
    let no_id = LPARAM::try_from(NIN_SELECT).unwrap();
    assert_eq!(tray_action(true, 0, no_id), None);
    let plain = LPARAM::try_from(WM_LBUTTONUP).unwrap();
    let icon = WPARAM::try_from(ICON_ID).unwrap();
    assert_eq!(tray_action(false, icon, plain), Some(TrayAction::Dashboard));
}
