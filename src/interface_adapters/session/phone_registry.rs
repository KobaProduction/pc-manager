use super::{
    Device,
    phone_store::{self, Entry},
};
use interprocess_communication::integrations::{AdminState, PhoneChange, PhoneDevice, PhoneGrants};
use phone_protocol::Ticket;
use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

#[derive(Clone)]
pub(super) struct Registry {
    book: Arc<Mutex<Book>>,
    pub enabled: watch::Receiver<bool>,
}

struct Book {
    path: PathBuf,
    entries: Option<Vec<Entry>>,
    online: BTreeMap<String, watch::Sender<PhoneGrants>>,
    enabled: watch::Sender<bool>,
    public: watch::Sender<Arc<AdminState>>,
}

impl Registry {
    pub async fn open(directory: PathBuf, public: watch::Sender<Arc<AdminState>>) -> Self {
        let path = directory.join("paired-phones.dat");
        let file = path.clone();
        let entries = tokio::task::spawn_blocking(move || phone_store::load(&file))
            .await
            .ok()
            .and_then(Result::ok);
        if entries.is_none() {
            eprintln!("Cannot load protected phone credentials");
        }
        Self::with_entries(path, entries, public)
    }
    fn with_entries(
        path: PathBuf,
        entries: Option<Vec<Entry>>,
        public: watch::Sender<Arc<AdminState>>,
    ) -> Self {
        let (notify, enabled) = watch::channel(false);
        let book = Book {
            path,
            entries,
            online: BTreeMap::new(),
            enabled: notify,
            public,
        };
        book.publish();
        Self {
            book: Arc::new(Mutex::new(book)),
            enabled,
        }
    }

    async fn edit<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Book) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let book = self.book.clone();
        tokio::task::spawn_blocking(move || {
            let mut state = book
                .lock()
                .map_err(|_| io::Error::other("phone registry"))?;
            let result = job(&mut state)?;
            state.publish();
            Ok(result)
        })
        .await
        .map_err(io::Error::other)?
    }

    pub fn prepare(pc: &Device, name: String, grants: PhoneGrants) -> io::Result<(Ticket, Entry)> {
        let ticket = Ticket {
            computer: pc.id.clone(),
            name: pc.name.clone(),
            id: random_hex::<16>()?,
            key: random_hex::<32>()?,
        };
        let entry = Self::entry(&ticket, name, grants);
        Ok((ticket, entry))
    }
    pub async fn commit(&self, entry: Entry) -> io::Result<()> {
        self.edit(move |book| book.insert(entry)).await
    }
    fn entry(ticket: &Ticket, name: String, grants: PhoneGrants) -> Entry {
        Entry {
            key: ticket.key.clone(),
            device: PhoneDevice {
                id: ticket.id.clone(),
                name,
                grants,
                online: false,
            },
        }
    }

    pub async fn lookup(&self, id: String) -> io::Result<Entry> {
        self.edit(move |book| {
            book.entries()?
                .iter()
                .find(|e| e.device.id == id)
                .cloned()
                .ok_or_else(denied)
        })
        .await
    }

    pub async fn attach(&self, entry: Entry) -> io::Result<watch::Receiver<PhoneGrants>> {
        self.edit(move |book| {
            let latest = book
                .entries()?
                .iter()
                .find(|saved| saved.device.id == entry.device.id && saved.key == entry.key)
                .ok_or_else(denied)?;
            // Subscribe with the handshake snapshot, then publish any intervening edits atomically.
            let (publish, current) = watch::channel(entry.device.grants);
            if latest.device.grants != entry.device.grants {
                publish.send_replace(latest.device.grants);
            }
            book.online.insert(entry.device.id, publish);
            Ok(current)
        })
        .await
    }

    pub async fn release(&self) {
        let _ = self
            .edit(|book| {
                book.online.retain(|_, stop| !stop.is_closed());
                Ok(())
            })
            .await;
    }

    pub async fn change(&self, change: PhoneChange) -> io::Result<()> {
        self.edit(move |book| book.change(&change)).await
    }
}

impl Book {
    fn entries(&self) -> io::Result<&[Entry]> {
        self.entries
            .as_deref()
            .ok_or_else(|| io::Error::other("phone storage unavailable"))
    }
    fn commit(&mut self, entries: Vec<Entry>) -> io::Result<()> {
        phone_store::save(&self.path, &entries)?;
        self.entries = Some(entries);
        Ok(())
    }
    fn insert(&mut self, entry: Entry) -> io::Result<()> {
        let mut entries = self.entries()?.to_vec();
        if entries.len() >= 32 {
            return Err(io::Error::other("phone limit reached"));
        }
        entries.push(entry);
        self.commit(entries)
    }

    fn change(&mut self, change: &PhoneChange) -> io::Result<()> {
        let id = match change {
            PhoneChange::Edit(id, _) | PhoneChange::Revoke(id) | PhoneChange::Disconnect(id) => id,
        };
        let mut entries = self.entries()?.to_vec();
        let index = entries
            .iter()
            .position(|e| e.device.id == *id)
            .ok_or_else(denied)?;
        if !matches!(change, PhoneChange::Disconnect(_)) {
            Self::update(&mut entries, index, change);
            self.commit(entries)?;
        }
        self.update_session(id, change);
        Ok(())
    }
    fn update_session(&mut self, id: &str, change: &PhoneChange) {
        if let PhoneChange::Edit(_, grants) = change {
            if let Some(session) = self.online.get(id) {
                session.send_if_modified(|old| std::mem::replace(old, *grants) != *grants);
            }
        } else {
            self.online.remove(id);
        }
    }
    fn update(entries: &mut Vec<Entry>, index: usize, change: &PhoneChange) {
        match change {
            PhoneChange::Edit(_, grants) => {
                entries[index].device.grants = *grants;
            }
            PhoneChange::Revoke(_) => {
                entries.remove(index);
            }
            PhoneChange::Disconnect(_) => {}
        }
    }
    fn devices(&self) -> Vec<PhoneDevice> {
        self.entries()
            .unwrap_or_default()
            .iter()
            .map(|entry| {
                let mut device = entry.device.clone();
                device.online = self.online.get(&device.id).is_some_and(|s| !s.is_closed());
                device
            })
            .collect()
    }
    fn publish(&self) {
        let devices = self.devices();
        let enabled = !devices.is_empty();
        self.enabled
            .send_if_modified(|old| std::mem::replace(old, enabled) != enabled);
        self.public.send_if_modified(|state| {
            if state.phones == devices {
                return false;
            }
            Arc::make_mut(state).phones = devices;
            true
        });
    }
}
fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}
fn random_hex<const N: usize>() -> io::Result<String> {
    use std::fmt::Write as _;
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    let mut value = String::with_capacity(2 * N);
    for byte in bytes {
        write!(value, "{byte:02x}").map_err(io::Error::other)?;
    }
    Ok(value)
}
