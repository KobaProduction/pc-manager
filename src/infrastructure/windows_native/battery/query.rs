//! Overlapped battery-class reads. The caller retains the buffers through cancellation.
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_IO_PENDING, HANDLE, WAIT_TIMEOUT},
    System::{
        IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED},
        Threading::CreateEventW,
    },
};

const IO_DEADLINE_MS: u32 = 2000;

#[allow(unsafe_code)]
fn completion_event() -> io::Result<OwnedHandle> {
    let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(event) })
}

/// # Safety
/// Both types must be the driver's documented plain data types for this read-only query.
#[allow(unsafe_code)]
pub(super) unsafe fn query<Input, Output: Default>(
    device: &OwnedHandle,
    code: u32,
    input: &Input,
) -> io::Result<Output> {
    let event = completion_event()?;
    let mut operation = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..Default::default()
    };
    let mut output = Output::default();
    let handle = device.as_raw_handle();
    let bytes = unsafe { submit(handle, code, input, &mut output, &mut operation) }?;
    if bytes as usize != size_of::<Output>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "incomplete battery response",
        ));
    }
    Ok(output)
}

#[allow(unsafe_code)]
unsafe fn submit<I, O>(
    handle: HANDLE,
    code: u32,
    input: &I,
    output: &mut O,
    operation: &mut OVERLAPPED,
) -> io::Result<u32> {
    let (input_size, output_size) = buffer_sizes::<I, O>()?;
    let mut bytes = 0;
    let completed = unsafe {
        DeviceIoControl(
            handle,
            code,
            ptr::from_ref(input).cast(),
            input_size,
            ptr::from_mut(output).cast(),
            output_size,
            &raw mut bytes,
            operation,
        )
    };
    if completed != 0 {
        return Ok(bytes);
    }
    pending(handle, operation)
}

fn buffer_sizes<I, O>() -> io::Result<(u32, u32)> {
    let input_size = u32::try_from(size_of::<I>()).map_err(io::Error::other)?;
    let output_size = u32::try_from(size_of::<O>()).map_err(io::Error::other)?;
    Ok((input_size, output_size))
}
#[allow(unsafe_code)]
fn pending(handle: HANDLE, operation: &OVERLAPPED) -> io::Result<u32> {
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_IO_PENDING.cast_signed()) {
        return Err(error);
    }
    let mut bytes = 0;
    let completed =
        unsafe { GetOverlappedResultEx(handle, operation, &raw mut bytes, IO_DEADLINE_MS, 0) };
    if completed != 0 {
        return Ok(bytes);
    }
    let error = io::Error::last_os_error();
    drain(handle, operation);
    if error.raw_os_error() == Some(WAIT_TIMEOUT.cast_signed()) {
        return Err(io::Error::from(io::ErrorKind::TimedOut));
    }
    Err(error)
}

#[allow(unsafe_code)]
fn drain(handle: HANDLE, operation: &OVERLAPPED) {
    let mut bytes = 0;
    // Cancellation may race successful completion. Drain it before the caller drops the buffers.
    unsafe {
        CancelIoEx(handle, operation);
        GetOverlappedResult(handle, operation, &raw mut bytes, 1);
    }
}
