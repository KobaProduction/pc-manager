use super::{Access, IntegrationClient, PhoneEvent, egui};
use std::{io, sync::mpsc, thread};
use tokio::sync::oneshot;

pub(super) struct Worker {
    _stop: oneshot::Sender<()>,
    pub(super) approval: Option<oneshot::Sender<()>>,
    pub(super) events: mpsc::Receiver<PhoneEvent>,
}

impl Worker {
    pub(super) fn start(
        client: IntegrationClient,
        access: Access,
        ctx: egui::Context,
    ) -> io::Result<Self> {
        let (approve, consent) = oneshot::channel();
        let (stop, cancel) = oneshot::channel();
        let (sender, events) = mpsc::channel();
        thread::Builder::new()
            .name("phone-lease".to_owned())
            .spawn(move || {
                let task = cancel_on_drop(cancel, watch(client, access, &sender, &ctx, consent));
                let result = worker_runtime().and_then(|rt| rt.block_on(task));
                if result.is_err() {
                    let _ = sender.send(PhoneEvent::Failed);
                }
                ctx.request_repaint();
            })?;
        Ok(Self {
            _stop: stop,
            approval: Some(approve),
            events,
        })
    }
}

async fn cancel_on_drop(
    cancel: oneshot::Receiver<()>,
    task: impl Future<Output = io::Result<()>>,
) -> io::Result<()> {
    tokio::select! {
        biased;
        _=cancel=>Ok(()),
        result=task=>result,
    }
}
fn worker_runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}
async fn watch(
    client: IntegrationClient,
    access: Access,
    sender: &mpsc::Sender<PhoneEvent>,
    ctx: &egui::Context,
    mut consent: oneshot::Receiver<()>,
) -> io::Result<()> {
    let mut lease = client
        .phone(access.address, access.grants, access.pairing)
        .await?;
    loop {
        let event = lease.next_event().await?;
        let pending = matches!(event, PhoneEvent::Approval(..));
        if sender.send(event).is_err() {
            return Ok(());
        }
        ctx.request_repaint();
        if pending {
            tokio::select! {
                result=&mut consent=>{result.map_err(io::Error::other)?;lease.approve().await?;}
                event=lease.next_event()=>{let _=sender.send(event?);return Ok(());},
            }
        }
    }
}
