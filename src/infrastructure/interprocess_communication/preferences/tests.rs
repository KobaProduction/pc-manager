use std::{io, path::PathBuf, time::Duration};

use domain::{
    BuildIdentity,
    preferences::{LanguagePreference, PreferenceChange, ThemePreference},
};
use serde_json::json;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader},
    time::timeout,
};

use super::{PreferenceChannel, PreferenceObserver, PreferenceView, decode_reply, send};

fn identity() -> BuildIdentity {
    BuildIdentity {
        version: "1.2.11".into(),
        build: "gfixture".into(),
    }
}

#[test]
fn reads_defaults_and_refuses_other_schemas() {
    let frame = r#"{"protocol":1,"version":"1.2.11","build":"gfixture","ok":true,"id":0,"snapshot":{"unowned":17}}"#;
    let reply = decode_reply(frame, &identity()).unwrap();
    let snapshot = reply.snapshot.unwrap();
    assert_eq!(snapshot.language, LanguagePreference::System);
    assert_eq!(snapshot.theme, ThemePreference::System);
    assert!(
        decode_reply(
            &frame.replace("\"unowned\":17", "\"schema\":2"),
            &identity()
        )
        .is_err()
    );
    assert!(decode_reply(&frame.replace("gfixture", "gother"), &identity()).is_err());
}

const LIMIT: Duration = Duration::from_secs(3);

enum Scenario {
    Language,
    Presets,
}
struct Fixture {
    observer: PreferenceObserver,
    server: tokio::task::JoinHandle<io::Result<()>>,
    _socket: UnixSocketCleanup,
}

impl Fixture {
    async fn start(scenario: Scenario) -> Self {
        let prefix = match scenario {
            Scenario::Language => "pref",
            Scenario::Presets => "preset-receipt",
        };
        let name = format!("koba-{prefix}-test-{}", std::process::id());
        let path = endpoint_path(&name);
        let (ready, server_started) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(fixture(path.clone(), ready, scenario));
        timeout(LIMIT, server_started).await.unwrap().unwrap();
        let channel = PreferenceChannel::new(name, identity()).unwrap();
        let observer = channel.observe(|| {}).unwrap();
        Self {
            observer,
            server,
            _socket: UnixSocketCleanup(path),
        }
    }
    async fn finish(self) {
        drop(self.observer);
        timeout(LIMIT, self.server).await.unwrap().unwrap().unwrap();
    }
    async fn next(&mut self) -> PreferenceView {
        timeout(LIMIT, self.observer.changed())
            .await
            .unwrap()
            .unwrap()
    }
    async fn wait_for_revision(&mut self, revision: u64) -> PreferenceSnapshot {
        timeout(LIMIT, async {
            loop {
                let state = self.observer.changed().await.unwrap();
                if let Some(snapshot) = state.snapshot
                    && !state.pending
                    && snapshot.revision == revision
                {
                    break snapshot;
                }
            }
        })
        .await
        .unwrap()
    }
}
use domain::preferences::PreferenceSnapshot;

#[tokio::test]
async fn preference_changes_wait_for_authority_and_touch_one_key() {
    let mut fixture = Fixture::start(Scenario::Language).await;
    let before = fixture.next().await;
    assert_eq!(
        before.snapshot.unwrap().language,
        LanguagePreference::English
    );
    assert!(
        fixture
            .observer
            .change(PreferenceChange::Language(LanguagePreference::Russian))
    );
    let snapshot = fixture.wait_for_revision(43).await;
    assert_eq!(snapshot.language, LanguagePreference::Russian);
    assert_eq!(snapshot.theme, ThemePreference::Dark);
    fixture.finish().await;
}
#[tokio::test]
async fn preset_receipt_distinguishes_rejection_acceptance_and_disconnect() {
    let mut fixture = Fixture::start(Scenario::Presets).await;
    assert!(fixture.next().await.connected);
    let observer = &fixture.observer;
    let rejected = observer.save_presets(42, Vec::new()).unwrap();
    assert!(!timeout(LIMIT, rejected).await.unwrap().unwrap());

    let accepted = observer.save_presets(42, Vec::new()).unwrap();
    assert!(timeout(LIMIT, accepted).await.unwrap().unwrap());

    let disconnected = observer.reset_presets(42).unwrap();
    assert!(timeout(LIMIT, disconnected).await.unwrap().is_err());
    fixture.finish().await;
}
#[cfg(unix)]
fn endpoint_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(name)
}

#[cfg(windows)]
fn endpoint_path(name: &str) -> PathBuf {
    PathBuf::from(format!(r"\\.\pipe\{name}"))
}

struct UnixSocketCleanup(PathBuf);
impl Drop for UnixSocketCleanup {
    fn drop(&mut self) {
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.0);
        #[cfg(windows)]
        let _ = &self.0;
    }
}

async fn fixture(
    path: PathBuf,
    ready: tokio::sync::oneshot::Sender<()>,
    scenario: Scenario,
) -> io::Result<()> {
    let socket = fixture_socket(path, ready).await?;
    match scenario {
        Scenario::Language => verify_handshake_and_change(socket).await,
        Scenario::Presets => verify_preset_receipts(socket).await,
    }
}
async fn fixture_socket(
    path: PathBuf,
    ready: tokio::sync::oneshot::Sender<()>,
) -> io::Result<impl AsyncRead + AsyncWrite + Unpin> {
    #[cfg(unix)]
    let socket = {
        let listener = tokio::net::UnixListener::bind(path)?;
        let _ = ready.send(());
        listener.accept().await?.0
    };
    #[cfg(windows)]
    let socket = {
        let socket = tokio::net::windows::named_pipe::ServerOptions::new()
            .first_pipe_instance(true)
            .create(path)?;
        let _ = ready.send(());
        socket.connect().await?;
        socket
    };
    Ok(socket)
}

async fn handshake(
    client: &mut tokio::io::Lines<impl tokio::io::AsyncBufRead + Unpin>,
    writer: &mut (impl AsyncWrite + Unpin),
) -> io::Result<()> {
    let hello: serde_json::Value =
        serde_json::from_str(&client.next_line().await?.unwrap()).unwrap();
    assert_eq!(hello["op"], "hello");
    send(writer, fixture_snapshot(0, 42, "en")).await
}
async fn verify_handshake_and_change(
    socket: impl AsyncRead + AsyncWrite + Unpin,
) -> io::Result<()> {
    let (reader, mut writer) = tokio::io::split(socket);
    let mut client = BufReader::new(reader).lines();
    handshake(&mut client, &mut writer).await?;
    let update: serde_json::Value =
        serde_json::from_str(&client.next_line().await?.unwrap()).unwrap();
    assert_eq!(
        update,
        json!({
            "protocol": 1, "version": "1.2.11", "build": "gfixture",
            "op": "update", "id": 1, "key": "language", "value": "ru"
        })
    );
    // The authority may broadcast before sending the correlated acknowledgement.
    send(&mut writer, fixture_snapshot(0, 43, "ru")).await?;
    send(&mut writer, fixture_snapshot(1, 43, "ru")).await?;
    assert!(client.next_line().await?.is_none());
    Ok(())
}

async fn verify_preset_receipts(socket: impl AsyncRead + AsyncWrite + Unpin) -> io::Result<()> {
    let (reader, mut writer) = tokio::io::split(socket);
    let mut client = BufReader::new(reader).lines();
    handshake(&mut client, &mut writer).await?;
    for id in 1..=3 {
        let request: serde_json::Value =
            serde_json::from_str(&client.next_line().await?.unwrap()).unwrap();
        assert_eq!(request["id"], id);
        assert_eq!(request["revision"], 42);
        if id == 3 {
            break;
        }
        // A broadcast can carry the submitted value before the matching reply.
        send(&mut writer, fixture_snapshot(0, 42, "en")).await?;
        let mut reply = fixture_snapshot(id, 42, "en");
        reply["ok"] = (id == 2).into();
        send(&mut writer, reply).await?;
    }
    Ok(())
}

fn fixture_snapshot(id: u64, revision: u64, language: &str) -> serde_json::Value {
    json!({
        "protocol": 1, "version": "1.2.11", "build": "gfixture", "ok": true, "id": id,
        "snapshot": {
            "schema": 1, "revision": revision, "unowned": {"keep": true},
            "ui": {"language": language, "theme": "dark", "homeAssistant": {"enabled": true}, "trayPresets": []}
        }
    })
}
