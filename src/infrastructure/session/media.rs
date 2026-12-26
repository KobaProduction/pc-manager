#[cfg(windows)]
#[path = "media/windows.rs"]
mod windows;

#[cfg(windows)]
pub use windows::{Observer, control};
