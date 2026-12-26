use crate::firmware;
use std::io;
use windows_native::battery::Battery;

pub(crate) struct NativeFirmware;

impl application::core::FirmwarePort for NativeFirmware {
    type Connection = firmware::Control;

    fn read(&self) -> io::Result<domain::firmware::FirmwareObservations> {
        firmware::read()
    }

    fn connect(&self) -> Result<Self::Connection, domain::controls::Outcome> {
        firmware::Control::open()
    }
}

impl application::core::FirmwareConnection for firmware::Control {
    fn charge(&self) -> Result<domain::ChargeLimit, domain::controls::Outcome> {
        self.charge()
    }

    fn verify(
        &self,
        command: domain::controls::FirmwareCommand,
    ) -> Result<bool, domain::controls::Outcome> {
        self.verify(command)
    }

    fn set(&self, command: domain::controls::FirmwareCommand) -> domain::controls::Outcome {
        self.set(command)
    }
}

#[derive(Default)]
pub(crate) struct NativeBattery(Battery);

impl application::core::BatteryPort for NativeBattery {
    fn read(&mut self) -> domain::Observation<domain::BatteryTelemetry> {
        self.0.read()
    }
}
