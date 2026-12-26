use crate::power_events::Subscriptions;
use std::{ffi::c_void, io, ptr, sync::LazyLock};
use tokio::sync::mpsc;
use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    System::{
        Power::{
            DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY,
            PowerRegisterSuspendResumeNotification, PowerSettingRegisterNotification,
            PowerSettingUnregisterNotification, PowerUnregisterSuspendResumeNotification,
        },
        SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING},
    },
    UI::WindowsAndMessaging::{
        DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND,
        PBT_POWERSETTINGCHANGE,
    },
};

static WATCHERS: LazyLock<Subscriptions<mpsc::Sender<()>>> = LazyLock::new(Subscriptions::new);

pub struct PowerWatch {
    id: usize,
    parameters: Option<Box<DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS>>,
    ac: *mut c_void,
    battery: *mut c_void,
    resume: *mut c_void,
}

impl PowerWatch {
    pub fn subscribe(changes: mpsc::Sender<()>) -> io::Result<Self> {
        let id = WATCHERS.insert(changes)?;
        let mut result = Self {
            id,
            parameters: Some(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
                Callback: Some(on_power_change),
                // This cookie is compared as an integer, never dereferenced.
                Context: ptr::without_provenance_mut(id),
            })),
            ac: ptr::null_mut(),
            battery: ptr::null_mut(),
            resume: ptr::null_mut(),
        };
        result.register()?;
        Ok(result)
    }

    #[allow(unsafe_code)]
    fn register(&mut self) -> io::Result<()> {
        let parameters = ptr::from_mut(self.parameters.as_deref_mut().unwrap()).cast::<c_void>();
        // Register with the same stable descriptor until all subscriptions are removed.
        unsafe {
            check(PowerSettingRegisterNotification(
                &GUID_ACDC_POWER_SOURCE,
                DEVICE_NOTIFY_CALLBACK,
                parameters,
                &raw mut self.ac,
            ))?;
            check(PowerSettingRegisterNotification(
                &GUID_BATTERY_PERCENTAGE_REMAINING,
                DEVICE_NOTIFY_CALLBACK,
                parameters,
                &raw mut self.battery,
            ))?;
        }
        self.register_resume(parameters)
    }
    #[allow(unsafe_code)]
    fn register_resume(&mut self, parameters: *mut c_void) -> io::Result<()> {
        unsafe {
            check(PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                parameters,
                &raw mut self.resume,
            ))
        }
    }
}

impl Drop for PowerWatch {
    fn drop(&mut self) {
        WATCHERS.remove(self.id);
        let removed = self.unregister();
        if !removed && let Some(parameters) = self.parameters.take() {
            // Windows can still own the callback descriptor if unregistration failed.
            let _ = Box::leak(parameters);
        }
    }
}

impl PowerWatch {
    #[allow(unsafe_code)]
    fn unregister(&self) -> bool {
        // Each non-null handle comes from its matching Windows registration function.
        let (ac, battery, resume) = unsafe {
            (
                self.ac.is_null()
                    || PowerSettingUnregisterNotification(self.ac as HPOWERNOTIFY) == ERROR_SUCCESS,
                self.battery.is_null()
                    || PowerSettingUnregisterNotification(self.battery as HPOWERNOTIFY)
                        == ERROR_SUCCESS,
                self.resume.is_null()
                    || PowerUnregisterSuspendResumeNotification(self.resume as HPOWERNOTIFY)
                        == ERROR_SUCCESS,
            )
        };
        ac && battery && resume
    }
}

extern "system" fn on_power_change(context: *const c_void, event: u32, _: *const c_void) -> u32 {
    if matches!(
        event,
        PBT_POWERSETTINGCHANGE | PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND
    ) && let Some(changes) = WATCHERS.try_get(context.addr())
    {
        let _ = changes.try_send(());
    }
    ERROR_SUCCESS
}

fn check(result: u32) -> io::Result<()> {
    if result == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result.cast_signed()))
    }
}
