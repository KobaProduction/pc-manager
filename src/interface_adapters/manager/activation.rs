use std::{
    io,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

use eframe::egui::{Context, ViewportCommand};
use interprocess_communication::{
    activation::{Host, Target, claim},
    installed::InstalledRuntime,
};
use tokio::sync::oneshot;

#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub struct Instance {
    state: Arc<Mutex<State>>,
    _stop: oneshot::Sender<()>,
}

#[derive(Default)]
struct State {
    requested: Option<Target>,
    context: Option<Context>,
    #[cfg(windows)]
    window: Option<std::num::NonZeroIsize>,
}

impl State {
    fn activate(&mut self, target: Target) {
        if target != Target::Current || self.requested.is_none() {
            self.requested = Some(target);
        }
        #[cfg(windows)]
        if let Some(window) = self.window {
            crate::window_activation::restore(window);
        }
        if let Some(context) = &self.context {
            context.request_repaint();
        }
    }
}

struct Listener {
    endpoint: String,
    identity: domain::BuildIdentity,
    requested: Target,
    state: Arc<Mutex<State>>,
}

impl Listener {
    fn new(runtime: &InstalledRuntime, requested: Target) -> Self {
        let state = State {
            requested: Some(requested),
            ..State::default()
        };
        Self {
            endpoint: runtime.session_endpoint.clone(),
            identity: runtime.identity.clone(),
            requested,
            state: Arc::new(Mutex::new(state)),
        }
    }

    fn start(self, ready: mpsc::SyncSender<io::Result<bool>>, closed: oneshot::Receiver<()>) {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        runtime.block_on(self.listen(ready, closed));
    }

    async fn listen(
        self,
        ready: mpsc::SyncSender<io::Result<bool>>,
        closed: oneshot::Receiver<()>,
    ) {
        let host = match claim(&self.endpoint, self.identity, self.requested).await {
            Ok(Some(host)) => host,
            reply => {
                let _ = ready.send(reply.map(|_| false));
                return;
            }
        };
        if ready.send(Ok(true)).is_ok() {
            serve(host, self.state, closed).await;
        }
    }
}
async fn serve(host: Host, server_state: Arc<Mutex<State>>, closed: oneshot::Receiver<()>) {
    tokio::select! {
        result = host.run(move |target| {
            if let Ok(mut state) = server_state.lock() {
                state.activate(target);
            }
        }) => {
            if let Err(error) = result { eprintln!("Manager activation: {error}"); }
        }
        _ = closed => {},
    }
}

impl Instance {
    pub fn start(runtime: &InstalledRuntime, requested: Target) -> io::Result<Option<Self>> {
        let listener = Listener::new(runtime, requested);
        let state = listener.state.clone();
        let (ready, result) = mpsc::sync_channel(1);
        let (stop, closed) = oneshot::channel();
        thread::Builder::new()
            .name("pc-manager-activation".into())
            .spawn(move || listener.start(ready, closed))?;
        let owned = result
            .recv_timeout(Duration::from_secs(8))
            .map_err(io::Error::other)??;
        Ok(owned.then_some(Self { state, _stop: stop }))
    }

    pub fn next(&self, context: &Context, frame: &eframe::Frame) -> Option<Target> {
        let mut state = self.state.lock().ok()?;
        if state.context.is_none() {
            state.context = Some(context.clone());
        }
        #[cfg(windows)]
        if let Ok(handle) = frame.window_handle()
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            state.window = Some(handle.hwnd);
        }
        #[cfg(not(windows))]
        let _ = frame;
        let target = state.requested.take()?;
        #[cfg(not(windows))]
        context.send_viewport_cmd(ViewportCommand::Minimized(false));
        context.send_viewport_cmd(ViewportCommand::Focus);
        Some(target)
    }
}
