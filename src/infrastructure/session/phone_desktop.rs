//! Windows interactive desktop only. No service elevation or clipboard access.
#![allow(unsafe_code)]
use application::session::phone::{Action, Desktop, Frame};
use std::{io, mem::size_of, ptr};
use windows_sys::Win32::{
    Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, GetDC, HALFTONE, HBITMAP, HDC, ReleaseDC, SRCCOPY,
        SelectObject, SetStretchBltMode, StretchBlt,
    },
    System::StationsAndDesktops::{
        CloseDesktop, DESKTOP_READOBJECTS, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
    },
    UI::{
        Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
            KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
            MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
            MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
            VK_BACK, VK_ESCAPE, VK_F5, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE,
            VK_MEDIA_PREV_TRACK, VK_NEXT, VK_PRIOR, VK_RETURN,
        },
        WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN},
    },
};

#[derive(Clone, Copy)]
pub(super) struct WindowsDesktop;

fn desktop_name() -> io::Result<String> {
    let mut name = [0u16; 64];
    read_desktop(&mut name)?;
    let end = name.iter().position(|v| *v == 0).unwrap_or_default();
    Ok(String::from_utf16_lossy(&name[..end]))
}
fn read_desktop(name: &mut [u16; 64]) -> io::Result<()> {
    // SAFETY: query only the current input desktop with a bounded UTF-16 buffer.
    let mut used = 0;
    let ok = unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            return Err(io::Error::last_os_error());
        }
        let ptr = name.as_mut_ptr().cast();
        let valid = GetUserObjectInformationW(desktop, UOI_NAME, ptr, 128, &raw mut used);
        CloseDesktop(desktop);
        valid != 0
    };
    if !ok {
        return Err(io::Error::other("Cannot identify desktop"));
    }
    Ok(())
}
impl Desktop for WindowsDesktop {
    fn ensure_interactive(&self) -> io::Result<()> {
        if desktop_name()?.eq_ignore_ascii_case("Default") {
            Ok(())
        } else {
            Err(io::Error::other("Desktop locked"))
        }
    }

    fn input(&self, action: Action) -> io::Result<()> {
        match action {
            Action::Sleep => return power_result(crate::system_actions::sleep()),
            Action::Shutdown => return power_result(crate::system_actions::shutdown()),
            _ => {}
        }
        let events = inputs(action);
        let count = u32::try_from(events.len()).map_err(io::Error::other)?;
        let size = i32::try_from(size_of::<INPUT>()).map_err(io::Error::other)?;
        // SAFETY: each tagged union is initialized for its INPUT type. Windows copies the array.
        if count > 0 && unsafe { SendInput(count, events.as_ptr(), size) } == count {
            Ok(())
        } else {
            Err(io::Error::other("Input refused"))
        }
    }

    fn audio(
        &self,
        action: application::session::phone::Audio,
    ) -> Option<(domain::controls::Percent, bool)> {
        use crate::audio;
        use application::session::phone::Audio;
        use domain::controls::Outcome;
        let result = match action {
            Audio::Read => Outcome::Confirmed,
            Audio::SetVolume(n) => audio::set_volume(n),
            Audio::SetMuted(muted) => audio::set_playback_muted(muted),
        };
        if result != Outcome::Confirmed {
            return None;
        }
        audio::volume().ok().map(|v| (v.percent, v.muted))
    }
    fn frame(&self) -> io::Result<Frame> {
        let capture = Capture::open()?;
        let width = usize::try_from(capture.width).map_err(io::Error::other)?;
        let height = usize::try_from(capture.height).map_err(io::Error::other)?;
        Ok(Frame {
            rgb: capture.rgb()?,
            size: (width, height),
        })
    }
}

fn power_result(outcome: domain::controls::Outcome) -> io::Result<()> {
    if matches!(outcome, domain::controls::Outcome::Accepted) {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

fn mouse(flags: u32, dx: i32, dy: i32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                ..MOUSEINPUT::default()
            },
        },
    }
}

fn keys(vk: u16, scan: u16, flags: u32) -> [INPUT; 2] {
    [0, KEYEVENTF_KEYUP].map(|extra| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags | extra,
                ..KEYBDINPUT::default()
            },
        },
    })
}

fn primary() -> [INPUT; 2] {
    [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP].map(|flag| mouse(flag, 0, 0, 0))
}
fn inputs(action: Action) -> Vec<INPUT> {
    match action {
        Action::Move(x, y) => vec![mouse(MOUSEEVENTF_MOVE, x.into(), y.into(), 0)],
        Action::Scroll(n) => vec![mouse(
            MOUSEEVENTF_WHEEL,
            0,
            0,
            (i32::from(n) * 120).cast_unsigned(),
        )],
        Action::Primary => primary().to_vec(),
        Action::MiddleClick => [MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP]
            .map(|flag| mouse(flag, 0, 0, 0))
            .to_vec(),
        Action::Secondary => [MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP]
            .map(|flag| mouse(flag, 0, 0, 0))
            .to_vec(),
        Action::Tap(x, y) => tap(x, y),
        other => keyboard_inputs(other),
    }
}
fn keyboard_inputs(action: Action) -> Vec<INPUT> {
    match action {
        Action::Type(text) => text
            .encode_utf16()
            .flat_map(|scan| keys(0, scan, KEYEVENTF_UNICODE))
            .collect(),
        Action::Enter => keys(VK_RETURN, 0, 0).to_vec(),
        Action::Backspace => keys(VK_BACK, 0, 0).to_vec(),
        Action::StartSlides => keys(VK_F5, 0, 0).to_vec(),
        Action::EndSlides => keys(VK_ESCAPE, 0, 0).to_vec(),
        other => extended_key(&other)
            .map(|key| keys(key, 0, KEYEVENTF_EXTENDEDKEY).to_vec())
            .unwrap_or_default(),
    }
}
fn extended_key(action: &Action) -> Option<u16> {
    Some(match action {
        Action::PreviousTrack => VK_MEDIA_PREV_TRACK,
        Action::PlayPause => VK_MEDIA_PLAY_PAUSE,
        Action::NextTrack => VK_MEDIA_NEXT_TRACK,
        Action::PreviousSlide => VK_PRIOR,
        Action::NextSlide => VK_NEXT,
        _ => return None,
    })
}
fn tap(x: u16, y: u16) -> Vec<INPUT> {
    let mut list = vec![mouse(
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
        x.into(),
        y.into(),
        0,
    )];
    list.extend(primary());
    list
}

struct Capture {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    pixels: *mut std::ffi::c_void,
    width: i32,
    height: i32,
}

impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: release the memory DC before its selected DIB, on the acquiring thread.
        unsafe {
            if !self.memory.is_null() {
                DeleteDC(self.memory);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.screen.is_null() {
                ReleaseDC(ptr::null_mut(), self.screen);
            }
        }
    }
}

impl Capture {
    fn screen() -> io::Result<(i32, i32, HDC)> {
        // SAFETY: the screen DC is owned by this guard until the frame is copied.
        let (w, h, screen) = unsafe {
            (
                GetSystemMetrics(SM_CXSCREEN),
                GetSystemMetrics(SM_CYSCREEN),
                GetDC(ptr::null_mut()),
            )
        };
        if screen.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok((w, h, screen))
    }
    fn open() -> io::Result<Self> {
        let (w, h, screen) = Self::screen()?;
        let mut frame = Self {
            screen,
            memory: ptr::null_mut(),
            bitmap: ptr::null_mut(),
            pixels: ptr::null_mut(),
            width: 0,
            height: 0,
        };
        if !(1..=65535).contains(&w) || !(1..=65535).contains(&h) {
            return Err(io::Error::other("Invalid display"));
        }
        let scale = w.max(h).max(1280);
        frame.width = (w * 1280 / scale).max(16) & !1;
        frame.height = (h * 1280 / scale).max(16) & !1;
        frame.allocate()?;
        frame.copy(w, h)?;
        Ok(frame)
    }

    fn info(&self) -> io::Result<BITMAPINFO> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).map_err(io::Error::other)?,
                biWidth: self.width,
                biHeight: -self.height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        Ok(info)
    }
    fn allocate(&mut self) -> io::Result<()> {
        let info = self.info()?;
        // SAFETY: all handles are checked before use and owned by the guard.
        unsafe {
            self.memory = CreateCompatibleDC(self.screen);
            self.bitmap = CreateDIBSection(
                self.screen,
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut self.pixels,
                ptr::null_mut(),
                0,
            );
            self.select()
        }
    }
    fn select(&self) -> io::Result<()> {
        // SAFETY: both handles belong to this capture, checked before selection.
        unsafe {
            if self.memory.is_null()
                || self.bitmap.is_null()
                || self.pixels.is_null()
                || SelectObject(self.memory, self.bitmap).is_null()
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn stretch(&self, w: i32, h: i32) -> bool {
        // SAFETY: dimensions are bounded and the guard owns both DCs.
        unsafe {
            StretchBlt(
                self.memory,
                0,
                0,
                self.width,
                self.height,
                self.screen,
                0,
                0,
                w,
                h,
                SRCCOPY,
            ) != 0
        }
    }
    fn copy(&self, w: i32, h: i32) -> io::Result<()> {
        // SAFETY: source bounds are the primary screen, destination matches the selected DIB.
        unsafe {
            SetStretchBltMode(self.memory, HALFTONE);
            if !self.stretch(w, h) || GdiFlush() == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn rgb(&self) -> io::Result<Vec<u8>> {
        let len = usize::try_from(self.width * self.height * 4).map_err(io::Error::other)?;
        // SAFETY: 32-bit top-down DIB rows have no padding, and GDI has flushed all writes.
        let data = unsafe { std::slice::from_raw_parts(self.pixels.cast::<u8>(), len) };
        Ok(data
            .chunks_exact(4)
            .flat_map(|p| [p[2], p[1], p[0]])
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phone_buttons_generate_balanced_input() {
        let middle = inputs(Action::MiddleClick);
        assert_eq!(middle.len(), 2);
        // SAFETY: generated events are tagged mouse and keyboard inputs respectively.
        assert_eq!(
            unsafe { middle[0].Anonymous.mi.dwFlags },
            MOUSEEVENTF_MIDDLEDOWN
        );
        assert_eq!(
            unsafe { middle[1].Anonymous.mi.dwFlags },
            MOUSEEVENTF_MIDDLEUP
        );
    }
    #[test]
    fn media_and_presentation_keys_are_released() {
        for (action, vk) in [
            (Action::NextSlide, VK_NEXT),
            (Action::StartSlides, VK_F5),
            (Action::PlayPause, VK_MEDIA_PLAY_PAUSE),
            (Action::PreviousTrack, VK_MEDIA_PREV_TRACK),
        ] {
            let pair = inputs(action);
            assert_eq!(pair.len(), 2);
            assert_eq!(unsafe { pair[0].Anonymous.ki.wVk }, vk);
            assert_ne!(unsafe { pair[1].Anonymous.ki.dwFlags } & KEYEVENTF_KEYUP, 0);
        }
    }
    #[test]
    fn unicode_and_normalized_taps_are_atomic_input_batches() {
        let text = inputs(Action::Type("Я📱".to_owned()));
        assert_eq!(text.len(), 6);
        for (pair, unit) in text.chunks_exact(2).zip("Я📱".encode_utf16()) {
            // SAFETY: the type check confirms the union member.
            assert_eq!(pair[0].r#type, INPUT_KEYBOARD);
            assert_eq!(unsafe { pair[0].Anonymous.ki.wScan }, unit);
        }
        let tap = inputs(Action::Tap(123, 456));
        assert_eq!(tap.len(), 3);
        assert!(tap.iter().all(|e| e.r#type == INPUT_MOUSE));
        assert_eq!(unsafe { tap[0].Anonymous.mi.dx }, 123);
        assert_eq!(unsafe { tap[2].Anonymous.mi.dwFlags }, MOUSEEVENTF_LEFTUP);
    }
}
