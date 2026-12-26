use std::{io, os::windows::process::CommandExt, path::Path, process::Command};

pub(crate) const NO_CONSOLE: u32 = 0x0800_0000;

pub(crate) fn launch_manager(path: &Path) -> io::Result<()> {
    Command::new(path)
        .creation_flags(NO_CONSOLE)
        .spawn()
        .map(|_| ())
}
