use std::io;
use tokio::sync::{mpsc, watch};

#[cfg(windows)]
pub(crate) struct ChargeReset {
    pub(crate) devices: watch::Receiver<domain::DeviceSnapshot>,
    pub(crate) commands: mpsc::Sender<interprocess_communication::controls::ControlJob>,
}

#[cfg(windows)]
impl ChargeReset {
    pub(crate) async fn confirm(&self) -> io::Result<()> {
        use domain::{
            ChargeLimit,
            controls::{Control, FirmwareCommand, Outcome},
        };

        let charge_limit = self.devices.borrow().charge_limit;
        if !domain::charge_reset_policy::requires_full_charge_reset(charge_limit) {
            return Ok(());
        }
        let command = Control::Firmware(FirmwareCommand::ChargeLimit(ChargeLimit::Full));
        if interprocess_communication::controls::dispatch(command, &self.commands).await
            == Outcome::Confirmed
        {
            Ok(())
        } else {
            Err(io::Error::other("full charge could not be confirmed"))
        }
    }
}
