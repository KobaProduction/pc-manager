use std::io;

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

pub struct Apartment;

impl Apartment {
    #[allow(unsafe_code)]
    pub fn enter() -> io::Result<Self> {
        // The guard keeps this thread's COM apartment initialized.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(io::Error::other)?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // Balance the initialization on the same thread.
        unsafe { CoUninitialize() };
    }
}
