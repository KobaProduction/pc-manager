use super::{Action, LocalDesktop, Output, live::Selected, phone};
use phone_protocol::video::ScreenEncoder;
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    time::{MissedTickBehavior, interval},
};

pub(super) async fn publish(
    mut active: watch::Receiver<Option<Selected>>,
    video: mpsc::Sender<Arc<[u8]>>,
    keyframe: Arc<AtomicBool>,
    access: &super::Access,
    desktop: impl LocalDesktop,
) -> io::Result<()> {
    let mut timer = interval(Duration::from_secs_f64(1.0 / 30.0));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        let display = wait_for_screen(&mut active).await?;
        let mut encoder = None;
        while !active.has_changed().map_err(io::Error::other)? {
            tokio::select! {
                changed=active.changed()=>{changed.map_err(io::Error::other)?;break;}
                _=timer.tick()=>{}
            }
            let Ok(permit) = video.try_reserve() else {
                continue;
            };
            let force = keyframe.swap(false, Ordering::AcqRel);
            let work = Capture::new(encoder, desktop, force, access.clone(), display);
            encoder = work.publish(permit, &active).await?;
        }
    }
}

async fn wait_for_screen(active: &mut watch::Receiver<Option<Selected>>) -> io::Result<Selected> {
    let current = active
        .wait_for(Option::is_some)
        .await
        .map_err(io::Error::other)?;
    (*current).ok_or_else(|| io::Error::other("no selected screen"))
}

struct Capture<D> {
    encoder: Option<ScreenEncoder>,
    desktop: D,
    force: bool,
    access: super::Access,
    display: Selected,
}
impl<D: LocalDesktop> Capture<D> {
    fn new(
        encoder: Option<ScreenEncoder>,
        desktop: D,
        force: bool,
        access: super::Access,
        display: Selected,
    ) -> Self {
        Self {
            encoder,
            desktop,
            force,
            access,
            display,
        }
    }
    async fn publish(
        self,
        permit: mpsc::Permit<'_, Arc<[u8]>>,
        active: &watch::Receiver<Option<Selected>>,
    ) -> io::Result<Option<ScreenEncoder>> {
        let access = self.access.clone();
        let display = self.display;
        let result = tokio::task::spawn_blocking(move || self.run())
            .await
            .map_err(io::Error::other)?;
        if active.has_changed().unwrap_or(true) || !access.policy().screen {
            return Ok(None);
        }
        let Ok((codec, frame)) = result else {
            access.lost(display)?;
            return Ok(None);
        };
        if !frame.is_empty() {
            permit.send(phone_protocol::video::tag_display(display.serial, frame).into());
        }
        Ok(Some(codec))
    }

    fn run(self) -> io::Result<(ScreenEncoder, Vec<u8>)> {
        if !self.access.policy().screen {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut codec = match self.encoder {
            Some(value) => value,
            None => ScreenEncoder::new()?,
        };
        let Output::Frame(frame) = phone::execute(
            &self.desktop,
            self.access.policy(),
            Action::Frame(self.display.bounds),
        )?
        else {
            return Err(io::Error::other("screen not available"));
        };
        let bytes = codec.encode(&frame.rgb, frame.size, self.force)?;
        self.desktop.ensure_interactive()?;
        Ok((codec, bytes))
    }
}
