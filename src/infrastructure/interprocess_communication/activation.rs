use std::{io, sync::Arc};

use domain::BuildIdentity;
use tokio::io::AsyncWriteExt;
use tokio_util::codec::FramedRead;

use crate::{
    UserListener, bounded, local_connect, next_frame,
    wire::{FrameCodec, invalid, parse_identity, send_json},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Current,
    Overview,
    #[cfg(windows)]
    PhoneTap,
    Updates,
}

impl Target {
    fn parse(value: &str) -> io::Result<Self> {
        match value {
            "current" => Ok(Self::Current),
            #[cfg(windows)]
            "phone-tap" => Ok(Self::PhoneTap),
            "overview" => Ok(Self::Overview),
            "updates" => Ok(Self::Updates),
            _ => Err(invalid("unknown Manager activation")),
        }
    }

    fn line(self) -> &'static [u8] {
        match self {
            Self::Current => b"current\n",
            #[cfg(windows)]
            Self::PhoneTap => b"phone-tap\n",
            Self::Overview => b"overview\n",
            Self::Updates => b"updates\n",
        }
    }
}

pub struct Host {
    listener: UserListener,
    identity: Arc<BuildIdentity>,
}

/// # Errors
/// Reports binding failures or an incompatible or unresponsive existing manager.
pub async fn claim(
    endpoint: &str,
    identity: BuildIdentity,
    requested: Target,
) -> io::Result<Option<Host>> {
    let endpoint = format!("{endpoint}.manager");
    match UserListener::bind(&endpoint) {
        Ok(listener) => Ok(Some(Host {
            listener,
            identity: Arc::new(identity),
        })),
        Err(bind) => send(&endpoint, &identity, requested)
            .await
            .map(|()| None)
            .map_err(|error| activation_error(bind, error)),
    }
}

fn activation_error(bind: io::Error, send: io::Error) -> io::Error {
    match send.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => bind,
        _ => send,
    }
}

impl Host {
    /// # Errors
    /// Returns an error if the activation listener cannot accept clients.
    pub async fn run(self, activate: impl Fn(Target) + Clone + Send + 'static) -> io::Result<()> {
        self.listener.serve(4, move |socket| {
            let activate = activate.clone();
            let identity = self.identity.clone();
            async move {
                let mut frames = FramedRead::new(socket, FrameCodec(64));
                let hello = serde_json::json!({"version": identity.version, "build": identity.build, "pid": std::process::id()});
                bounded(send_json(frames.get_mut(), hello)).await?;
                let target = Target::parse(&bounded(next_frame(&mut frames)).await?)?;
                activate(target);
                bounded(frames.get_mut().write_all(b"activated\n")).await
            }
        }).await
    }
}

async fn send(endpoint: &str, identity: &BuildIdentity, target: Target) -> io::Result<()> {
    let socket = bounded(local_connect(endpoint)).await?;
    let mut frames = FramedRead::new(socket, FrameCodec(512));
    let hello = bounded(next_frame(&mut frames)).await?;
    if parse_identity(hello.as_bytes())? != *identity {
        return Err(invalid("an incompatible Manager instance is running"));
    }
    #[cfg(windows)]
    grant_foreground(&hello);
    bounded(frames.get_mut().write_all(target.line())).await?;
    if bounded(next_frame(&mut frames)).await? == "activated" {
        Ok(())
    } else {
        Err(invalid("Manager activation was not acknowledged"))
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn grant_foreground(hello: &str) {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(hello)
        && let Some(pid) = value["pid"]
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .filter(|pid| *pid != 0 && *pid != u32::MAX)
    {
        // A user-launched secondary instance can pass foreground permission to the existing Manager.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid) };
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    struct Running {
        endpoint: String,
        build: BuildIdentity,
        task: tokio::task::JoinHandle<io::Result<()>>,
        delivered: tokio::sync::mpsc::Receiver<Target>,
    }
    fn identity(digit: &str) -> BuildIdentity {
        BuildIdentity {
            version: "1.2.11".into(),
            build: format!("g{}", digit.repeat(40)),
        }
    }

    async fn start() -> Running {
        let endpoint = format!("KobaManagerActivationTest.{}", std::process::id());
        let build = identity("1");
        let host = claim(&endpoint, build.clone(), Target::Current)
            .await
            .unwrap()
            .unwrap();
        let (sender, delivered) = tokio::sync::mpsc::channel(1);
        let task = tokio::spawn(host.run(move |target| {
            let _ = sender.try_send(target);
        }));
        Running {
            endpoint,
            build,
            task,
            delivered,
        }
    }

    #[tokio::test]
    async fn second_instance_selects_the_requested_page_and_rejects_another_payload() {
        let Running {
            endpoint,
            build,
            task,
            mut delivered,
        } = start().await;
        for target in [Target::Updates, Target::PhoneTap] {
            let result = claim(&endpoint, build.clone(), target).await.unwrap();
            assert!(result.is_none());
            assert_eq!(delivered.recv().await, Some(target));
        }
        let incompatible = identity("2");
        let rejected = claim(&endpoint, incompatible, Target::Overview).await;
        assert!(rejected.is_err());
        assert!(delivered.try_recv().is_err());
        task.abort();
    }
}
