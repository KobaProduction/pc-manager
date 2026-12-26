use std::{io, ptr};
use windows::Win32::Foundation::RECT;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, SIZE},
    Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
        CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC,
        HGDIOBJ, SelectObject,
    },
    UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow},
};

pub(super) struct Surface {
    pub(super) size: SIZE,
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    #[cfg(test)]
    pub(super) pixels: *const u32,
}

impl Surface {
    fn bitmap_info(size: SIZE) -> io::Result<BITMAPINFO> {
        Ok(BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).map_err(io::Error::other)?,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        })
    }

    pub(super) fn dc(&self) -> HDC {
        self.dc
    }

    #[allow(unsafe_code)]
    pub(super) fn new(size: SIZE) -> io::Result<Self> {
        let info = Self::bitmap_info(size)?;
        let dc = unsafe { CreateCompatibleDC(ptr::null_mut()) };
        if dc.is_null() {
            return Err(io::Error::last_os_error());
        }
        let result = Self::attach_bitmap(dc, &info, size);
        if result.is_err() {
            unsafe { DeleteDC(dc) };
        }
        result
    }

    #[allow(unsafe_code)]
    fn attach_bitmap(dc: HDC, info: &BITMAPINFO, size: SIZE) -> io::Result<Self> {
        let mut pixels = ptr::null_mut();
        let data = &raw mut pixels;
        let bitmap =
            unsafe { CreateDIBSection(dc, info, DIB_RGB_COLORS, data, ptr::null_mut(), 0) };
        if bitmap.is_null() {
            return Err(io::Error::last_os_error());
        }
        let previous = Self::select_bitmap(dc, bitmap)?;
        Ok(Self {
            size,
            dc,
            bitmap,
            previous,
            #[cfg(test)]
            pixels: pixels.cast(),
        })
    }

    #[allow(unsafe_code)]
    fn select_bitmap(dc: HDC, bitmap: HBITMAP) -> io::Result<HGDIOBJ> {
        let previous = unsafe { SelectObject(dc, bitmap) };
        if previous.is_null() {
            let error = io::Error::last_os_error();
            unsafe { DeleteObject(bitmap) };
            return Err(error);
        }
        Ok(previous)
    }

    fn blend() -> io::Result<BLENDFUNCTION> {
        Ok(BLENDFUNCTION {
            BlendOp: u8::try_from(AC_SRC_OVER).map_err(io::Error::other)?,
            SourceConstantAlpha: 255,
            AlphaFormat: u8::try_from(AC_SRC_ALPHA).map_err(io::Error::other)?,
            ..Default::default()
        })
    }

    pub(super) fn bounds(&self) -> RECT {
        RECT {
            right: self.size.cx,
            bottom: self.size.cy,
            ..RECT::default()
        }
    }

    /// The compositor takes a copy while the source DC and its bitmap are alive.
    #[allow(unsafe_code)]
    pub(super) fn present(&self, window: HWND, position: POINT) -> io::Result<()> {
        let blend = Self::blend()?;
        let ok = unsafe {
            UpdateLayeredWindow(
                window,
                ptr::null_mut(),
                &raw const position,
                &raw const self.size,
                self.dc,
                &POINT::default(),
                0,
                &raw const blend,
                ULW_ALPHA,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Surface {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}
