#[cfg(target_os = "linux")]
use crate::linux_device::desktop;
use crate::telemetry::SystemTelemetry;
#[cfg(windows)]
use crate::{audio, brightness, energy_saver, media, power_schemes};
use application::session::remote_status::Projection;
use std::{io, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::{MissedTickBehavior, interval},
};

pub async fn sample(
    mut invalidate: mpsc::Receiver<()>,
    state: watch::Sender<Projection>,
) -> io::Result<()> {
    let mut sampler = Sampler::new();
    let mut tick = interval(Duration::from_secs(10));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        let full = tokio::select! {
            _=tick.tick()=>true,
            Some(())=invalidate.recv()=>true,
            ()=sampler.media_changed()=>false,
        };
        let refresh = full || state.borrow().revision == 0;
        let (worker, observed) = sampler.sample(refresh, &state).await?;
        sampler = worker;
        publish(&state, observed);
    }
}

fn publish(state: &watch::Sender<Projection>, mut observed: Projection) {
    state.send_if_modified(|previous| {
        observed.revision = previous.revision;
        if observed == *previous && previous.revision != 0 {
            return false;
        }
        observed.revision += 1;
        *previous = observed;
        true
    });
}

struct Sampler {
    system: SystemTelemetry,
    #[cfg(windows)]
    changes: mpsc::Receiver<()>,
    #[cfg(windows)]
    media: media::Observer,
}

#[cfg(windows)]
impl Sampler {
    fn new() -> Self {
        let (media, changes) = media::Observer::new();
        Self {
            system: SystemTelemetry::default(),
            changes,
            media,
        }
    }

    async fn media_changed(&mut self) {
        if self.changes.recv().await.is_none() {
            std::future::pending::<()>().await;
        }
    }

    async fn sample(
        mut self,
        full: bool,
        state: &watch::Sender<Projection>,
    ) -> io::Result<(Self, Projection)> {
        let metrics = metrics(self.system, full, state);
        let (metrics, playback) = tokio::join!(metrics, self.media.reconcile());
        let (media, snapshot) = playback?;
        let (system, mut observed) = metrics?;
        self.system = system;
        self.media = media;
        observed.media = snapshot;
        Ok((self, observed))
    }
}

#[cfg(windows)]
async fn metrics(
    system: SystemTelemetry,
    full: bool,
    state: &watch::Sender<Projection>,
) -> io::Result<(SystemTelemetry, Projection)> {
    if full {
        observe(system).await
    } else {
        Ok((system, state.borrow().clone()))
    }
}

#[cfg(windows)]
async fn observe(mut system: SystemTelemetry) -> io::Result<(SystemTelemetry, Projection)> {
    tokio::task::spawn_blocking(move || {
        let mut observed = desktop_metrics();
        observed.system = system.sample();
        (system, observed)
    })
    .await
    .map_err(io::Error::other)
}

#[cfg(windows)]
fn desktop_metrics() -> Projection {
    let output = volume();
    let (scheme, schemes) = power_schemes::observe().ok().map_or_else(
        || (None, Vec::new()),
        |value| (Some(value.active), value.entries),
    );
    let saver_control = energy_saver::observe().is_ok_and(|value| value.controllable);
    Projection {
        output,
        scheme,
        schemes,
        saver_control,
        brightness: brightness::observe()
            .ok()
            .map(domain::controls::Percent::get),
        lock: true,
        shutdown: true,
        ..Projection::default()
    }
}

#[cfg(windows)]
fn volume() -> Option<(u8, bool)> {
    audio::volume()
        .ok()
        .map(|value| (value.percent.get(), value.muted))
}

#[cfg(target_os = "linux")]
impl Sampler {
    fn new() -> Self {
        Self {
            system: SystemTelemetry::default(),
        }
    }

    async fn media_changed(&mut self) {
        std::future::pending::<()>().await;
    }

    async fn sample(
        mut self,
        _full: bool,
        _state: &watch::Sender<Projection>,
    ) -> io::Result<(Self, Projection)> {
        let task = tokio::task::spawn_blocking(move || {
            let sample = self.system.sample();
            (self, sample)
        });
        let (desktop, metrics) = tokio::join!(desktop::observe(), task);
        let (worker, system) = metrics.map_err(io::Error::other)?;
        let observed = Projection {
            output: desktop.volume,
            media: linux_media(desktop.playback),
            lock: desktop.lock,
            shutdown: desktop.shutdown,
            system,
            ..Projection::default()
        };
        Ok((worker, observed))
    }
}

#[cfg(target_os = "linux")]
fn linux_media(
    playback: Option<application::session::remote_status::PlaybackStatus>,
) -> application::session::remote_status::Media {
    use application::session::remote_status::Media;
    use domain::controls::Playback;
    let commands = if playback.is_some() {
        vec![
            Playback::Play,
            Playback::Pause,
            Playback::Next,
            Playback::Previous,
        ]
    } else {
        Vec::new()
    };
    Media { playback, commands }
}

#[test]
fn first_empty_observation_is_published_only_once() {
    let (publisher, subscriber) = watch::channel(Projection::default());
    publish(&publisher, Projection::default());
    publish(&publisher, Projection::default());
    assert_eq!(subscriber.borrow().revision, 1);
}
