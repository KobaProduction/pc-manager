use super::{Action, LocalDesktop, Output, PhoneEvent, phone};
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
    mut active: watch::Receiver<bool>,
    video: mpsc::Sender<Arc<[u8]>>,
    keyframe: Arc<AtomicBool>,
    events: mpsc::Sender<PhoneEvent>,
    desktop: impl LocalDesktop,
) -> io::Result<()> {
    let mut timer = interval(Duration::from_secs_f64(1.0 / 30.0));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        wait_for_screen(&mut active).await?;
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
            let work = Capture::new(encoder, desktop, force, events.clone());
            encoder = work.publish(permit, &active).await?;
        }
    }
}

async fn wait_for_screen(active: &mut watch::Receiver<bool>) -> io::Result<()> {
    active
        .wait_for(|enabled| *enabled)
        .await
        .map_err(io::Error::other)?;
    Ok(())
}

struct Capture<D> {
    encoder: Option<ScreenEncoder>,
    desktop: D,
    force: bool,
    events: mpsc::Sender<PhoneEvent>,
}
impl<D: LocalDesktop> Capture<D> {
    fn new(
        encoder: Option<ScreenEncoder>,
        desktop: D,
        force: bool,
        events: mpsc::Sender<PhoneEvent>,
    ) -> Self {
        Self {
            encoder,
            desktop,
            force,
            events,
        }
    }
    async fn publish(
        self,
        permit: mpsc::Permit<'_, Arc<[u8]>>,
        active: &watch::Receiver<bool>,
    ) -> io::Result<Option<ScreenEncoder>> {
        let (codec, frame) = tokio::task::spawn_blocking(move || self.run())
            .await
            .map_err(io::Error::other)??;
        if active.has_changed().unwrap_or(true) {
            return Ok(None);
        }
        if !frame.is_empty() {
            permit.send(frame.into());
        }
        Ok(Some(codec))
    }

    fn run(self) -> io::Result<(ScreenEncoder, Vec<u8>)> {
        if self.events.is_closed() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut codec = match self.encoder {
            Some(value) => value,
            None => ScreenEncoder::new()?,
        };
        let Output::Frame(frame) = phone::execute(&self.desktop, true, Action::Frame)? else {
            return Err(io::Error::other("screen not available"));
        };
        let bytes = codec.encode(&frame.rgb, frame.size, self.force)?;
        self.desktop.ensure_interactive()?;
        Ok((codec, bytes))
    }
}
