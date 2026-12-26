use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};

use domain::nfc::Status;
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_BUSY, ERROR_DEVICE_NOT_CONNECTED, ERROR_FILE_NOT_FOUND,
        ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, ERROR_SHARING_VIOLATION, ERROR_TIMEOUT,
        GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, WriteFile},
    System::{
        IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
        Threading::{
            CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
        },
    },
};

const OPEN_CONTROLLER: u32 = 0x0400_0400;
const WRITE_READ: u32 = 0x0400_0410;
const WAIT_INTERRUPT: u32 = 0x0400_0420;
const IO_TIMEOUT: u32 = 1_500;

pub struct Device(OwnedHandle);

impl Device {
    pub fn open() -> Result<Self, Status> {
        let device = Self(open_endpoint()?);
        device.transfer(Some(OPEN_CONTROLLER), &[], &mut [], None)?;
        Ok(device)
    }

    pub fn exchange(&self, command: &[u8], reply: &mut [u8]) -> Result<(), Status> {
        self.transfer(Some(WRITE_READ), command, reply, None)
    }

    pub fn write(&self, bytes: &[u8]) -> Result<(), Status> {
        self.transfer(None, bytes, &mut [], None)
    }

    pub fn wait_interrupt(&self, stop: &StopEvent) -> Result<(), Status> {
        self.transfer(Some(WAIT_INTERRUPT), &[], &mut [], Some(stop))
    }

    fn transfer(
        &self,
        code: Option<u32>,
        input: &[u8],
        output: &mut [u8],
        stop: Option<&StopEvent>,
    ) -> Result<(), Status> {
        let event = event()?;
        let mut operation = OVERLAPPED {
            hEvent: event.as_raw_handle(),
            ..Default::default()
        };
        let mut request = Transfer {
            device: self,
            input,
            output,
        };
        let transferred = request.submit(code, &mut operation, stop)?;
        if !request.output.is_empty() && transferred as usize != request.output.len() {
            return Err(Status::Failed);
        }
        Ok(())
    }
}

#[allow(unsafe_code)]
fn open_endpoint() -> Result<OwnedHandle, Status> {
    let path: Vec<u16> = r"\\.\SPBNFC01".encode_utf16().chain([0]).collect();
    // This is the exclusively opened endpoint of the already qualified driver.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(last_status());
    }
    // A successful CreateFileW transfers ownership of the handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

struct Transfer<'a> {
    device: &'a Device,
    input: &'a [u8],
    output: &'a mut [u8],
}

impl Transfer<'_> {
    fn submit(
        &mut self,
        code: Option<u32>,
        operation: &mut OVERLAPPED,
        stop: Option<&StopEvent>,
    ) -> Result<u32, Status> {
        // Keep both buffers and the operation at fixed addresses through completion or cancellation.
        let mut transferred = 0;
        let immediate = match code {
            Some(code) => self.control(code, operation, &mut transferred)?,
            None => self.write(operation, &mut transferred)?,
        };
        if immediate {
            return Ok(transferred);
        }
        let error = native_error();
        if error != ERROR_IO_PENDING {
            return Err(status(error));
        }
        self.complete(operation, stop)
    }

    #[allow(unsafe_code)]
    fn control(
        &mut self,
        code: u32,
        operation: &mut OVERLAPPED,
        transferred: &mut u32,
    ) -> Result<bool, Status> {
        let input_len = length(self.input)?;
        let output_len = length(self.output)?;
        // The sizes correspond to the borrowed slices retained by submit.
        Ok(unsafe {
            DeviceIoControl(
                self.device.0.as_raw_handle(),
                code,
                self.input.as_ptr().cast(),
                input_len,
                self.output.as_mut_ptr().cast(),
                output_len,
                transferred,
                operation,
            )
        } != 0)
    }

    #[allow(unsafe_code)]
    fn write(&self, operation: &mut OVERLAPPED, transferred: &mut u32) -> Result<bool, Status> {
        let size = length(self.input)?;
        // The input remains borrowed until the driver completes this operation.
        Ok(unsafe {
            WriteFile(
                self.device.0.as_raw_handle(),
                self.input.as_ptr(),
                size,
                transferred,
                operation,
            )
        } != 0)
    }

    #[allow(unsafe_code)]
    fn complete(&self, operation: &OVERLAPPED, stop: Option<&StopEvent>) -> Result<u32, Status> {
        let handle = self.device.0.as_raw_handle();
        let mut transferred = 0;
        if let Err(status) = wait(operation, stop) {
            // Drain the cancelled request before releasing any borrowed storage.
            unsafe {
                CancelIoEx(handle, operation);
                GetOverlappedResult(handle, operation, &raw mut transferred, 1);
            }
            return Err(status);
        }
        // Only this operation can signal its event.
        if unsafe { GetOverlappedResult(handle, operation, &raw mut transferred, 0) } == 0 {
            return Err(last_status());
        }
        Ok(transferred)
    }
}

fn length(bytes: &[u8]) -> Result<u32, Status> {
    u32::try_from(bytes.len()).map_err(|_| Status::InvalidData)
}

#[allow(unsafe_code)]
fn wait(operation: &OVERLAPPED, stop: Option<&StopEvent>) -> Result<(), Status> {
    // Only interrupt requests have a shutdown event and no deadline.
    let waited = unsafe {
        match stop {
            Some(stop) => {
                let handles = [operation.hEvent, stop.0.as_raw_handle()];
                WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE)
            }
            None => WaitForSingleObject(operation.hEvent, IO_TIMEOUT),
        }
    };
    match waited {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err(Status::TimedOut),
        _ => Err(Status::Failed),
    }
}

pub struct StopEvent(OwnedHandle);

impl StopEvent {
    pub fn new() -> Result<Self, Status> {
        event().map(Self)
    }

    #[allow(unsafe_code)]
    pub fn signal(&self) {
        // A manual-reset event can wake the interrupt worker once teardown starts.
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }

    #[allow(unsafe_code)]
    pub fn signalled(&self) -> bool {
        // Zero timeout checks the state without blocking.
        (unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) }) == WAIT_OBJECT_0
    }
}

#[allow(unsafe_code)]
fn event() -> Result<OwnedHandle, Status> {
    // The event is unnamed and owned by this process.
    let handle = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if handle.is_null() {
        return Err(last_status());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

#[allow(unsafe_code)]
fn native_error() -> u32 {
    // Read the calling thread's last Win32 error without translating it through i32.
    unsafe { windows_sys::Win32::Foundation::GetLastError() }
}

fn last_status() -> Status {
    status(native_error())
}
fn status(error: u32) -> Status {
    match error {
        ERROR_ACCESS_DENIED => Status::Denied,
        ERROR_BUSY | ERROR_SHARING_VIOLATION => Status::Busy,
        ERROR_DEVICE_NOT_CONNECTED | ERROR_FILE_NOT_FOUND | ERROR_OPERATION_ABORTED => {
            Status::Unavailable
        }
        ERROR_TIMEOUT | WAIT_TIMEOUT => Status::TimedOut,
        _ => Status::Failed,
    }
}
