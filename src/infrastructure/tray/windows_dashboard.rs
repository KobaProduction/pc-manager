use std::{
    io::{self, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
};

use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::process_launch::NO_CONSOLE;

#[derive(Clone, Copy, Debug)]
pub enum Intent {
    Toggle([i32; 4]),
    Show([i32; 4]),
    Hide,
}

pub struct Host {
    commands: mpsc::SyncSender<Intent>,
    pid: Arc<AtomicU32>,
}

impl Host {
    pub fn start(manager: PathBuf) -> io::Result<Self> {
        let (commands, requests) = mpsc::sync_channel(16);
        let pid = Arc::new(AtomicU32::new(0));
        let observed = pid.clone();
        thread::Builder::new()
            .name("pc-manager-tray-dashboard".into())
            .spawn(move || serve(&manager, &observed, &requests))?;
        Ok(Self { commands, pid })
    }

    pub fn request(&self, intent: Intent) {
        if !matches!(intent, Intent::Hide) {
            grant_foreground(self.pid());
        }
        if let Err(error) = self.commands.try_send(intent) {
            eprintln!("Koba tray dashboard: {error}");
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid.load(Ordering::Acquire)
    }
}

fn serve(manager: &Path, observed: &AtomicU32, requests: &mpsc::Receiver<Intent>) {
    let mut child = spawn(manager, observed).ok();
    while let Ok(intent) = requests.recv() {
        if let Err(error) = deliver(manager, observed, &mut child, intent) {
            eprintln!("Koba tray dashboard: {error}");
        }
    }
    if let Some(mut process) = child {
        // EOF makes the popup exit even if its native window is hidden.
        process.stdin.take();
        let _ = process.wait();
    }
}

fn spawn(manager: &Path, pid: &AtomicU32) -> io::Result<Child> {
    let child = Command::new(manager)
        .arg("--tray-dashboard")
        .stdin(Stdio::piped())
        .creation_flags(NO_CONSOLE)
        .spawn();
    pid.store(child.as_ref().map_or(0, Child::id), Ordering::Release);
    child
}

fn deliver(
    manager: &Path,
    pid: &AtomicU32,
    child: &mut Option<Child>,
    intent: Intent,
) -> io::Result<()> {
    for attempt in 0..2 {
        prepare(manager, pid, child, intent)?;
        let Some(process) = child.as_mut() else {
            return Ok(());
        };
        let Err(failure) = send(process, intent) else {
            return Ok(());
        };
        retire(child, pid);
        if !failure.retryable(intent, attempt) {
            return Err(failure.into_error());
        }
    }
    Err(io::Error::other("the dashboard input pipe is unavailable"))
}

impl DeliveryError {
    fn retryable(&self, intent: Intent, attempt: usize) -> bool {
        matches!(self, Self::BeforeDelimiter(_)) && attempt == 0 && !matches!(intent, Intent::Hide)
    }
    fn into_error(self) -> io::Error {
        match self {
            Self::BeforeDelimiter(error) | Self::Uncertain(error) => error,
        }
    }
}

fn prepare(
    manager: &Path,
    pid: &AtomicU32,
    child: &mut Option<Child>,
    intent: Intent,
) -> io::Result<()> {
    if child
        .as_mut()
        .is_some_and(|process| !matches!(process.try_wait(), Ok(None)))
    {
        retire(child, pid);
    }
    if child.is_none() && !matches!(intent, Intent::Hide) {
        *child = Some(spawn(manager, pid)?);
        grant_foreground(pid.load(Ordering::Acquire));
    }
    Ok(())
}

enum DeliveryError {
    BeforeDelimiter(io::Error),
    Uncertain(io::Error),
}
fn send(process: &mut Child, intent: Intent) -> Result<(), DeliveryError> {
    let pipe = process
        .stdin
        .as_mut()
        .ok_or_else(|| DeliveryError::BeforeDelimiter(io::ErrorKind::BrokenPipe.into()))?;
    send_intent(pipe, intent)
}

fn send_intent(pipe: &mut impl Write, intent: Intent) -> Result<(), DeliveryError> {
    pipe.write_all(intent.body().as_bytes())
        .map_err(DeliveryError::BeforeDelimiter)?;
    // The popup may already have consumed the click once a delimiter was attempted.
    pipe.write_all(b"\n").map_err(DeliveryError::Uncertain)
}

fn retire(child: &mut Option<Child>, pid: &AtomicU32) {
    if let Some(mut process) = child.take() {
        let _ = process.kill();
        let _ = process.wait();
        pid.store(0, Ordering::Release);
    }
}

impl Intent {
    fn body(self) -> String {
        let (verb, [left, top, right, bottom]) = match self {
            Self::Toggle(bounds) => ("toggle", bounds),
            Self::Show(bounds) => ("show", bounds),
            Self::Hide => return "hide".into(),
        };
        format!("{verb} {left} {top} {right} {bottom}")
    }
}

#[allow(unsafe_code)]
fn grant_foreground(pid: u32) {
    if pid != 0 {
        // The Explorer callback can transfer its foreground grant to the popup process.
        unsafe { AllowSetForegroundWindow(pid) };
    }
}

#[cfg(test)]
#[test]
fn failure_at_the_delimiter_must_not_replay_a_toggle() {
    let click = Intent::Toggle([-100, -50, 0, 0]);
    let mut body = vec![0; click.body().len()];
    assert!(matches!(
        send_intent(&mut body.as_mut_slice(), click),
        Err(DeliveryError::Uncertain(_))
    ));
    assert!(matches!(
        send_intent(&mut &mut body[..1], click),
        Err(DeliveryError::BeforeDelimiter(_))
    ));
}
