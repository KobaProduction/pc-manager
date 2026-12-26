//! Bounded `SetupAPI` enumeration of battery device interfaces.
use std::{io, mem::offset_of, ptr};
use windows_sys::Win32::{
    Devices::DeviceAndDriverInstallation::{
        DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
        SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
    },
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS, INVALID_HANDLE_VALUE},
    System::Power::GUID_DEVICE_BATTERY,
};

fn record_size<T>() -> io::Result<u32> {
    u32::try_from(size_of::<T>()).map_err(io::Error::other)
}

pub(super) struct DeviceList(HDEVINFO);

impl DeviceList {
    #[allow(unsafe_code)]
    pub(super) fn new() -> io::Result<Self> {
        // The SetupAPI output handle owns a list for the battery interface class.
        let list = unsafe {
            SetupDiGetClassDevsW(
                &GUID_DEVICE_BATTERY,
                ptr::null(),
                ptr::null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        };
        if list == INVALID_HANDLE_VALUE as HDEVINFO {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(list))
        }
    }

    #[allow(unsafe_code)]
    fn interface(&self, index: u32) -> io::Result<Option<SP_DEVICE_INTERFACE_DATA>> {
        let mut item = SP_DEVICE_INTERFACE_DATA {
            cbSize: record_size::<SP_DEVICE_INTERFACE_DATA>()?,
            ..Default::default()
        };
        let found = unsafe {
            SetupDiEnumDeviceInterfaces(
                self.0,
                ptr::null(),
                &GUID_DEVICE_BATTERY,
                index,
                &raw mut item,
            )
        };
        if found != 0 {
            return Ok(Some(item));
        }
        end_of_list(io::Error::last_os_error())
    }
    pub(super) fn path(&self, index: u32) -> io::Result<Option<Vec<u16>>> {
        let Some(item) = self.interface(index)? else {
            return Ok(None);
        };
        let required = self.path_size(&item)?;
        let mut data = vec![0u32; (required as usize).div_ceil(size_of::<u32>())];
        data[0] = record_size::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>()?;
        self.fill(&item, &mut data, required)?;
        device_path(&data, required as usize).map(Some)
    }

    #[allow(unsafe_code)]
    fn path_size(&self, item: &SP_DEVICE_INTERFACE_DATA) -> io::Result<u32> {
        let mut required = 0;
        // A null details buffer asks SetupAPI for the size of the subsequent UTF-16 record.
        let sized = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                self.0,
                item,
                ptr::null_mut(),
                0,
                &raw mut required,
                ptr::null_mut(),
            )
        };
        validate_size(sized, required, &io::Error::last_os_error())
    }

    #[allow(unsafe_code)]
    fn fill(
        &self,
        item: &SP_DEVICE_INTERFACE_DATA,
        data: &mut [u32],
        required: u32,
    ) -> io::Result<()> {
        if required as usize > size_of_val(data) {
            return Err(invalid_path());
        }
        let detail = data.as_mut_ptr().cast();
        let ok = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                self.0,
                item,
                detail,
                required,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

fn end_of_list(error: io::Error) -> io::Result<Option<SP_DEVICE_INTERFACE_DATA>> {
    if error.raw_os_error() == Some(ERROR_NO_MORE_ITEMS.cast_signed()) {
        Ok(None)
    } else {
        Err(error)
    }
}

fn validate_size(success: i32, required: u32, error: &io::Error) -> io::Result<u32> {
    let minimum = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
    if success != 0
        || error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER.cast_signed())
        || !(minimum..=65536).contains(&(required as usize))
    {
        return Err(invalid_path());
    }
    Ok(required)
}

fn invalid_path() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid battery device path")
}

#[allow(unsafe_code)]
fn device_path(data: &[u32], size: usize) -> io::Result<Vec<u16>> {
    let offset = offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
    if size > size_of_val(data) || size <= offset || !size.is_multiple_of(2) {
        return Err(invalid_path());
    }
    // u32 storage is aligned for u16, and initialized up to the supplied byte count.
    let words = unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<u16>(), size / 2) };
    let path = words.get(offset / 2..).ok_or_else(invalid_path)?;
    let end = path
        .iter()
        .position(|code| *code == 0)
        .filter(|end| *end != 0)
        .ok_or_else(invalid_path)?;
    Ok(path[..=end].to_vec())
}

impl Drop for DeviceList {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // The list was returned by SetupDiGetClassDevsW and is destroyed once.
        unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn path_terminator_must_be_inside_the_reported_record() {
        let data = [8, 0x0042_0041, 0];
        assert_eq!(super::device_path(&data, 10).unwrap(), [65, 66, 0]);
        for length in [0, 4, 8, 9, 14] {
            assert!(super::device_path(&data, length).is_err());
        }
    }
}
