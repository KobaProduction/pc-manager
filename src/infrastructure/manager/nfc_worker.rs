use domain::nfc::{Snapshot, Status, WriteRequest, ndef::MAX_MESSAGE_BYTES};
use interprocess_communication::nfc::NfcChannel;
use std::sync::Arc;
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
    sync::mpsc as desktop,
    thread,
    time::Duration,
};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep_until, timeout},
};

pub(crate) enum Event {
    Observed(Snapshot),
    Disconnected,
    Written(Status),
    Refreshed(Snapshot),
    Imported(u64, Result<Option<Vec<u8>>, Status>),
    Exported(u64, Result<(), Status>),
}

pub(crate) enum Command {
    Write(WriteRequest),
    Refresh,
}

#[derive(Clone)]
struct Output {
    events: desktop::Sender<Event>,
    notify: Arc<dyn Fn() + Send + Sync>,
}

impl Output {
    fn deliver(&self, event: Event) {
        if self.events.send(event).is_ok() {
            (self.notify)();
        }
    }
}

pub(crate) struct Client {
    events: desktop::Receiver<Event>,
    output: Output,
    access: mpsc::Sender<Command>,
}

impl Client {
    pub(crate) fn connect(
        channel: NfcChannel,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let (client, work) = Self::channels(Arc::new(notify));
        let output = client.output.clone();
        thread::Builder::new()
            .name("koba-nfc-client".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                match result {
                    Ok(runtime) => runtime.block_on(follow(channel, work, &output)),
                    Err(_) => output.deliver(Event::Disconnected),
                }
            })?;
        Ok(client)
    }

    fn channels(notify: Arc<dyn Fn() + Send + Sync>) -> (Self, mpsc::Receiver<Command>) {
        let (sender, events) = desktop::channel();
        let (access, work) = mpsc::channel(1);
        let output = Output {
            events: sender,
            notify,
        };
        (
            Self {
                events,
                output,
                access,
            },
            work,
        )
    }

    #[cfg(test)]
    pub(crate) fn disconnected() -> Self {
        Self::channels(Arc::new(|| {})).0
    }

    pub(crate) fn next(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
    pub(crate) fn send(&self, command: Command) -> bool {
        self.access.try_send(command).is_ok()
    }
    pub(crate) fn file_task(&self, operation: FileOperation) -> io::Result<()> {
        let output = self.output.clone();
        thread::Builder::new()
            .name("koba-nfc-file".into())
            .spawn(move || output.deliver(operation.perform()))?;
        Ok(())
    }
}

async fn follow(channel: NfcChannel, mut work: mpsc::Receiver<Command>, output: &Output) {
    while observe(&channel, &mut work, output).await.is_err() {
        output.deliver(Event::Disconnected);
        let reconnect = Instant::now() + Duration::from_secs(10);
        loop {
            tokio::select! {
                () = sleep_until(reconnect) => break,
                command = work.recv() => match command {
                    Some(Command::Write(_)) => output.deliver(Event::Written(Status::Unavailable)),
                    Some(Command::Refresh) => output.deliver(Event::Refreshed(
                        channel.refresh().await.unwrap_or_default(),
                    )),
                    None => return,
                }
            }
        }
    }
}

async fn observe(
    channel: &NfcChannel,
    work: &mut mpsc::Receiver<Command>,
    output: &Output,
) -> io::Result<()> {
    let mut observer = channel.subscribe().await?;
    let first = timeout(Duration::from_secs(3), observer.changed()).await??;
    output.deliver(Event::Observed(first));
    loop {
        tokio::select! {
            state = observer.changed() => output.deliver(Event::Observed(state?)),
            request = work.recv() => {
                let event = match request {
                    Some(Command::Write(request)) => Event::Written(
                        channel.write(request).await.unwrap_or(Status::Unavailable),
                    ),
                    Some(Command::Refresh) => Event::Refreshed(channel.refresh().await.unwrap_or_default()),
                    None => return Ok(()),
                };
                output.deliver(event);
            }
        }
    }
}

pub(crate) enum FileOperation {
    Import(u64),
    Export(u64, Vec<u8>),
}

impl FileOperation {
    fn perform(self) -> Event {
        let dialog = rfd::FileDialog::new().add_filter("NDEF", &["ndef"]);
        match self {
            Self::Import(generation) => {
                let result = dialog.pick_file().map(|path| read_file(&path)).transpose();
                Event::Imported(generation, result)
            }
            Self::Export(generation, bytes) => {
                let result = dialog
                    .set_file_name("koba-tag.ndef")
                    .save_file()
                    .map_or(Ok(()), |path| save_file(&path, &bytes));
                Event::Exported(generation, result)
            }
        }
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>, Status> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|error| file_error(&error))?
        .take((MAX_MESSAGE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| file_error(&error))?;
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(Status::InvalidData);
    }
    Ok(bytes)
}

fn save_file(path: &Path, bytes: &[u8]) -> Result<(), Status> {
    let directory = path.parent().ok_or(Status::InvalidData)?;
    let mut staging =
        tempfile::NamedTempFile::new_in(directory).map_err(|error| file_error(&error))?;
    staging
        .write_all(bytes)
        .map_err(|error| file_error(&error))?;
    staging
        .as_file()
        .sync_all()
        .map_err(|error| file_error(&error))?;
    staging
        .persist(path)
        .map_err(|error| file_error(&error.error))?;
    Ok(())
}

fn file_error(error: &io::Error) -> Status {
    if error.kind() == io::ErrorKind::PermissionDenied {
        Status::Denied
    } else {
        Status::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::nfc::{Draft, ndef::Record};
    fn ready(content: Vec<u8>) -> Snapshot {
        Snapshot {
            status: Status::Ready,
            field: Some(false),
            writable: true,
            max_content_size: 1020,
            content,
            ..Default::default()
        }
    }
    #[test]
    fn export_preserves_unedited_ndef_and_import_does_not_change_the_tag() {
        // Text "Hi" with the valid four-byte payload length encoding.
        let content = b"\xc1\x01\x00\x00\x00\x05T\x02enHi";
        let state = ready(content.to_vec());
        let mut draft = Draft::from_snapshot(&state).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("tag.ndef");
        save_file(&file, &draft.bytes().unwrap()).unwrap();
        assert_eq!(read_file(&file).unwrap(), content);

        let next =
            ready(domain::nfc::ndef::encode(&[Record::text("Привет", "ru").unwrap()]).unwrap());
        save_file(&file, &next.content).unwrap();
        draft.import(&read_file(&file).unwrap()).unwrap();
        let write = draft.prepare(&state).unwrap();
        assert_eq!(write.expected, content);
        assert_eq!(write.content, next.content);
        let reopened = Draft::from_snapshot(&state).unwrap();
        assert_eq!(reopened.bytes().unwrap(), content);
    }
}
