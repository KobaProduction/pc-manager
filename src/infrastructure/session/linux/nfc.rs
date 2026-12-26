#[path = "../nfc/host.rs"]
pub mod host;

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
};

use domain::nfc::{Snapshot, Status, WriteRequest};
use tokio::sync::mpsc;

use crate::tag_memory::TagMemory;

const I2C_SLAVE: libc::c_ulong = 0x0703;
const I2C_RDWR: libc::c_ulong = 0x0707;
const I2C_M_RD: u16 = 1;

pub struct Tag {
    link: Option<Bus>,
}

impl Tag {
    pub fn new(_: mpsc::Sender<()>) -> Self {
        Self { link: None }
    }
}

impl application::session::nfc::TagPort for Tag {
    fn read(&mut self) -> Snapshot {
        self.observe().unwrap_or_else(|status| {
            if status == Status::Unavailable {
                self.link.take();
            }
            crate::tag_memory::unavailable(status)
        })
    }

    fn program(&self, request: &WriteRequest) -> Result<(), Status> {
        self.link
            .as_ref()
            .ok_or(Status::Unavailable)?
            .write_message(request)
    }
}

impl Tag {
    fn observe(&mut self) -> Result<Snapshot, Status> {
        if self.link.is_none() {
            self.link = Some(Bus::discover()?);
        }
        self.link.as_ref().ok_or(Status::Unavailable)?.snapshot()
    }
}

struct Bus {
    file: File,
    address: u16,
}

impl Bus {
    fn discover() -> Result<Self, Status> {
        let device = discover_tag()?;
        if fs::symlink_metadata(device.join("driver")).is_ok() {
            return Err(Status::Busy);
        }
        let address = address(&device).ok_or(Status::Incompatible)?;
        let path = adapter_path(&device).ok_or(Status::Unavailable)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|error| status(&error))?;
        claim(&file, address)?;
        Ok(Self { file, address })
    }
}

fn discover_tag() -> Result<PathBuf, Status> {
    let entries = match fs::read_dir("/sys/bus/i2c/devices") {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Status::Absent),
        Err(error) => return Err(status(&error)),
    };
    let mut tags = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| identified(path));
    let device = tags.next().ok_or(Status::Absent)?;
    if tags.next().is_some() {
        return Err(Status::Incompatible);
    }
    Ok(device)
}

impl TagMemory for Bus {
    #[allow(unsafe_code)]
    fn exchange(&self, input: &[u8], reply: &mut [u8]) -> Result<(), Status> {
        let mut messages = messages(self.address, input, reply)?;
        let request = Transfer {
            messages: messages.as_mut_ptr(),
            count: 2,
        };
        // The kernel copies the input and writes only the reply buffer for this combined transaction.
        let transferred =
            unsafe { libc::ioctl(self.file.as_raw_fd(), I2C_RDWR, &raw const request) };
        match transferred {
            2 => Ok(()),
            value if value < 0 => Err(status(&io::Error::last_os_error())),
            _ => Err(Status::Failed),
        }
    }

    fn write_bytes(&self, input: &[u8]) -> Result<(), Status> {
        match (&self.file).write(input) {
            Ok(count) if count == input.len() => Ok(()),
            Ok(_) => Err(Status::UnknownOutcome),
            Err(error) => Err(status(&error)),
        }
    }

    fn native_events(&self) -> bool {
        false
    }
}

fn messages(address: u16, input: &[u8], reply: &mut [u8]) -> Result<[Message; 2], Status> {
    Ok([
        Message {
            address,
            flags: 0,
            len: u16::try_from(input.len()).map_err(|_| Status::InvalidData)?,
            buffer: input.as_ptr().cast_mut(),
        },
        Message {
            address,
            flags: I2C_M_RD,
            len: u16::try_from(reply.len()).map_err(|_| Status::InvalidData)?,
            buffer: reply.as_mut_ptr(),
        },
    ])
}

#[repr(C)]
struct Message {
    address: u16,
    flags: u16,
    len: u16,
    buffer: *mut u8,
}

#[repr(C)]
struct Transfer {
    messages: *mut Message,
    count: u32,
}

#[allow(unsafe_code)]
fn claim(file: &File, address: u16) -> Result<(), Status> {
    let fd = file.as_raw_fd();
    // I2C_SLAVE respects kernel ownership of the qualified address.
    unsafe {
        if libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) != 0 {
            return Err(status(&io::Error::last_os_error()));
        }
        if libc::ioctl(fd, I2C_SLAVE, libc::c_ulong::from(address)) != 0 {
            return Err(status(&io::Error::last_os_error()));
        }
    }
    Ok(())
}

fn identified(path: &Path) -> bool {
    read(path, "name").is_some_and(|name| matches!(name.as_str(), "NTAG5332" | "NTAG5332:00"))
        || read(path, "firmware_node/hid").as_deref() == Some("NTAG5332")
}

fn adapter_path(device: &Path) -> Option<PathBuf> {
    let canonical = device.canonicalize().ok()?;
    for parent in canonical.ancestors().skip(1) {
        let Some(name) = parent.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name
            .strip_prefix("i2c-")
            .is_some_and(|bus| !bus.is_empty() && bus.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return Some(Path::new("/dev").join(name));
        }
    }
    None
}

fn address(device: &Path) -> Option<u16> {
    let name = device.file_name()?.to_str()?;
    if let Some((bus, address)) = name.split_once('-')
        && !bus.is_empty()
        && bus.bytes().all(|byte| byte.is_ascii_digit())
    {
        return u16::from_str_radix(address, 16)
            .ok()
            .filter(|address| (8..=0x77).contains(address));
    }
    let dmi = Path::new("/sys/class/dmi/id");
    (read(dmi, "board_name").as_deref() == Some("TM2309")
        && read(dmi, "bios_version").as_deref() == Some("RMAMT6B0P0A0A"))
    .then_some(0x54)
}

fn read(path: &Path, file: &str) -> Option<String> {
    fs::read_to_string(path.join(file))
        .ok()
        .map(|value| value.trim().to_owned())
}

fn status(error: &io::Error) -> Status {
    match error.raw_os_error() {
        Some(libc::EACCES | libc::EPERM) => Status::Denied,
        Some(libc::EBUSY | libc::EAGAIN) => Status::Busy,
        Some(libc::ETIMEDOUT) => Status::TimedOut,
        Some(libc::ENOENT | libc::ENODEV) => Status::Unavailable,
        _ => Status::Failed,
    }
}
