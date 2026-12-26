//! Win32 receives monotonically allocated cookies instead of Rust references.
//! A callback delayed past unregistration cannot target a new subscriber.
use std::{collections::HashMap, io, sync::Mutex};

pub struct Subscriptions<S> {
    state: Mutex<State<S>>,
}

struct State<S> {
    senders: HashMap<usize, S>,
    next: usize,
}

impl<S: Clone> Subscriptions<S> {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State {
                senders: HashMap::new(),
                next: 1,
            }),
        }
    }

    pub fn insert(&self, sender: S) -> io::Result<usize> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("power notification registry unavailable"))?;
        let key = state.next;
        state.next = key
            .checked_add(1)
            .ok_or_else(|| io::Error::other("power notification IDs exhausted"))?;
        state.senders.insert(key, sender);
        Ok(key)
    }

    pub fn get(&self, key: usize) -> Option<S> {
        self.state.lock().ok()?.senders.get(&key).cloned()
    }

    pub fn try_get(&self, key: usize) -> Option<S> {
        self.state.try_lock().ok()?.senders.get(&key).cloned()
    }

    pub fn remove(&self, key: usize) {
        if let Ok(mut state) = self.state.lock() {
            state.senders.remove(&key);
        }
    }
}

#[test]
fn delayed_callback_cannot_reach_the_next_subscriber() {
    let listeners = Subscriptions::new();
    let first = listeners.insert("first").unwrap();
    listeners.remove(first);
    let next = listeners.insert("second").unwrap();
    assert_eq!(listeners.try_get(first), None);
    assert_eq!(listeners.get(next), Some("second"));
}
