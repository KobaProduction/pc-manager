use domain::controls::{Control, Outcome};
use interprocess_communication::controls::ControlClient;
use std::{io, sync::mpsc as desktop, thread};
use tokio::sync::mpsc;

pub struct ControlWorker {
    pub requests: mpsc::Sender<Control>,
    pub completed: desktop::Receiver<Outcome>,
}

impl ControlWorker {
    pub fn connect(client: ControlClient, notify: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (requests, commands) = mpsc::channel(1);
        let (reply, completed) = desktop::channel();
        thread::Builder::new()
            .name("device-actions".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                if let Ok(runtime) = runtime {
                    runtime.block_on(serve(client, commands, reply, notify));
                }
            })?;
        Ok(Self {
            requests,
            completed,
        })
    }
}

async fn serve(
    client: ControlClient,
    mut commands: mpsc::Receiver<Control>,
    reply: desktop::Sender<Outcome>,
    notify: impl Fn(),
) {
    while let Some(command) = commands.recv().await {
        let outcome = match client.execute(command).await {
            Ok(outcome) => outcome,
            Err(error) if error.kind() == io::ErrorKind::TimedOut => Outcome::Unknown,
            Err(_) => Outcome::Unavailable,
        };
        if reply.send(outcome).is_err() {
            break;
        }
        notify();
    }
}
