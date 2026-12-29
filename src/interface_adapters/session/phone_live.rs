//! An authenticated session owns one selected display and follows its device's live grants.
use super::{
    Action, LocalDesktop, Message, Output, PhoneGrants, Reply, execute, permissions, phone,
    protocol_grants,
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Selected {
    pub bounds: phone::Display,
    pub serial: u32,
}
type Stream = Option<Selected>;
use tokio::sync::{mpsc, watch};

#[derive(Clone)]
pub(super) struct Access {
    grants: watch::Receiver<PhoneGrants>,
    stream: watch::Sender<Stream>,
    outgoing: mpsc::Sender<Message>,
    sequence: Option<Arc<AtomicU32>>,
}
impl Access {
    pub(super) fn new(
        grants: watch::Receiver<PhoneGrants>,
        outgoing: mpsc::Sender<Message>,
        live: bool,
    ) -> (Self, watch::Receiver<Stream>) {
        let (stream, active) = watch::channel(None);
        (
            Self {
                grants,
                stream,
                outgoing,
                sequence: live.then(|| Arc::new(AtomicU32::new(1))),
            },
            active,
        )
    }
    pub(super) fn policy(&self) -> phone::Permissions {
        if self.closed() {
            return phone::Permissions::default();
        }
        permissions(*self.grants.borrow())
    }
    pub(super) fn closed(&self) -> bool {
        self.stream.is_closed() || self.grants.has_changed().is_err()
    }
    pub(super) async fn update(&self) -> io::Result<()> {
        let mut current = self.grants.clone();
        while current.changed().await.is_ok() {
            let grants = *current.borrow_and_update();
            if !grants.screen {
                self.stop();
            }
            self.notify(Reply::Permissions(protocol_grants(grants)))?;
        }
        Ok(())
    }
    fn notify(&self, reply: Reply) -> io::Result<()> {
        if self.sequence.is_none() {
            return Ok(());
        }
        self.outgoing
            .try_send(Message::Status(reply))
            .map_err(io::Error::other)
    }
    pub(super) fn stop(&self) {
        let _ = self.stream.send_replace(None);
    }
    pub(super) fn lost(&self, display: Selected) -> io::Result<()> {
        let removed = self.stream.send_if_modified(|active| {
            if *active != Some(display) {
                return false;
            }
            *active = None;
            true
        });
        if removed && self.policy().screen {
            self.notify(Reply::Displays(0, 0, 0))?;
        }
        Ok(())
    }
    pub(super) async fn select(
        &self,
        index: u8,
        desktop: impl LocalDesktop,
    ) -> io::Result<Option<Reply>> {
        let monitors = enumerate(desktop).await?;
        if !self.policy().screen {
            return Ok(Some(Reply::Denied));
        }
        let count = u8::try_from(monitors.len()).unwrap_or_default();
        if index >= count {
            self.stop();
            self.notify(Reply::Displays(0, 0, 0))?;
            return Ok(None);
        }
        let serial = self
            .sequence
            .as_ref()
            .map_or(0, |seq| seq.fetch_add(1, Ordering::Relaxed));
        let bounds = monitors[usize::from(index)];
        self.notify(Reply::Displays(index, count, serial))?;
        let _ = self.stream.send_replace(Some(Selected { bounds, serial }));
        Ok(None)
    }
    pub(super) async fn tap(
        &self,
        serial: u32,
        x: u16,
        y: u16,
        desktop: impl LocalDesktop,
    ) -> io::Result<Option<Reply>> {
        let Some(display) = *self.stream.borrow() else {
            return Ok(Some(Reply::Denied));
        };
        if serial != display.serial {
            return Ok(Some(Reply::Denied));
        }
        let action = Action::Tap(display.bounds, x, y);
        match execute(action, self, desktop).await {
            Ok(Output::Applied) => Ok(None),
            _ => Ok(Some(Reply::Denied)),
        }
    }
}

async fn enumerate(desktop: impl LocalDesktop) -> io::Result<Vec<phone::Display>> {
    let list = tokio::task::spawn_blocking(move || {
        desktop.ensure_interactive()?;
        desktop.displays()
    })
    .await
    .map_err(io::Error::other)?;
    Ok(list.unwrap_or_default())
}
impl Access {
    pub(super) async fn layouts(
        &self,
        mut changes: watch::Receiver<()>,
        desktop: impl LocalDesktop,
    ) -> io::Result<()> {
        loop {
            changes.changed().await.map_err(io::Error::other)?;
            let Some(selected) = *self.stream.borrow() else {
                continue;
            };
            let list = enumerate(desktop).await?;
            if self.policy().screen && *self.stream.borrow() == Some(selected) {
                self.refresh(selected, &list)?;
            }
        }
    }
    fn refresh(&self, selected: Selected, list: &[phone::Display]) -> io::Result<()> {
        let Some(index) = list.iter().position(|&bounds| bounds == selected.bounds) else {
            return self.lost(selected);
        };
        let count = u8::try_from(list.len()).map_err(io::Error::other)?;
        let index = u8::try_from(index).map_err(io::Error::other)?;
        self.notify(Reply::Displays(index, count, selected.serial))
    }
}
