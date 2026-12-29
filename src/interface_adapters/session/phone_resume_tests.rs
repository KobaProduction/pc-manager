use super::*;
use phone_protocol::{Command, Reply, Ticket};
use std::net::Ipv4Addr;
use tokio::{io::AsyncWriteExt, sync::watch};

fn state() -> watch::Sender<Arc<AdminState>> {
    watch::channel(Arc::new(AdminState {
        phones: vec![],
        addresses: vec![],
        settings: domain::integrations::IntegrationSettings::default(),
        mcp_ready: false,
        mcp_authority: None,
        home_assistant_ready: false,
        home_assistant_activity: std::collections::BTreeMap::new(),
    }))
    .0
}

async fn hub(dir: &tempfile::TempDir, state: &watch::Sender<Arc<AdminState>>) -> Hub {
    let device = Device {
        id: "1234".repeat(16),
        name: "Test PC".to_owned(),
    };
    Hub::new(dir.path().into(), state.clone(), Arc::new(device), None).await
}

async fn streams() -> (TcpStream, TcpStream) {
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let mobile = TcpStream::connect(socket.local_addr().unwrap())
        .await
        .unwrap();
    (socket.accept().await.unwrap().0, mobile)
}

async fn peers(name: &str) -> (Endpoint, Endpoint) {
    let (pc, phone) = streams().await;
    let grants = PhoneGrants::default();
    let code = phone_protocol::invitation().unwrap();
    let (host, client) = tokio::join!(
        Endpoint::connect(pc, &code, Some(protocol_grants(grants))),
        Endpoint::connect_named(phone, &code, None, Some(name))
    );
    (host.unwrap(), client.unwrap())
}

async fn register(service: &Hub, name: &str) -> (Ticket, Endpoint) {
    let (mut server, mut client) = peers(name).await;
    let model = server.registration.take().unwrap();
    assert_eq!(model, name);
    assert!(client.grants.controls.input);
    assert!(client.grants.controls.media);
    assert!(client.grants.controls.slides);
    let enroll = service.enroll(server, model, PhoneGrants::default());
    let (result, ticket) = tokio::join!(enroll, store(&mut client));
    result.unwrap();
    (ticket, client)
}

async fn store(client: &mut Endpoint) -> Ticket {
    let Some(Message::Paired(ticket)) = client.receive.recv().await else {
        panic!("missing key")
    };
    client.send.send(Message::Stored).await.unwrap();
    assert_eq!(client.receive.recv().await, Some(Message::Registered));
    ticket
}

#[tokio::test]
async fn incomplete_storage_never_grants_access() {
    let directory = tempfile::tempdir().unwrap();
    let public = state();
    let service = hub(&directory, &public).await;
    let (server, mut client) = peers("Tablet").await;
    let enroll = service.enroll(server, "Tablet".into(), PhoneGrants::default());
    let (result, ()) = tokio::join!(enroll, refuse_storage(&mut client));
    assert!(result.is_err());
    assert!(public.borrow().phones.is_empty());
}

async fn refuse_storage(client: &mut Endpoint) {
    assert!(matches!(
        client.receive.recv().await,
        Some(Message::Paired(_))
    ));
    client
        .send
        .send(Message::Input(Command::Ping))
        .await
        .unwrap();
}
async fn resume(service: &Hub, ticket: &Ticket) -> io::Result<Endpoint> {
    let (pc, mut phone) = streams().await;
    phone.write_all(ticket.id.as_bytes()).await?;
    let (server, client) = tokio::join!(
        service.resume(pc),
        Endpoint::connect(phone, &ticket.key, None)
    );
    server?;
    client
}

async fn denied(peer: &mut Endpoint, command: Command) {
    peer.send.send(Message::Input(command)).await.unwrap();
    assert_eq!(
        peer.receive.recv().await,
        Some(Message::Status(Reply::Denied))
    );
}

#[tokio::test]
async fn phone_trust_persists_and_revoked_keys_cannot_reconnect() {
    let directory = tempfile::tempdir().unwrap();
    let public = state();
    let service = hub(&directory, &public).await;
    let (ticket, peer) = register(&service, "Tablet").await;
    drop(peer);
    verify_protected(&directory, &ticket);
    let restarted = hub(&directory, &state()).await;
    reject_other_key(&restarted, &ticket).await;
    let mut active = resume(&restarted, &ticket).await.unwrap();
    denied(&mut active, Command::Stream(true)).await;
    restarted
        .change(PhoneChange::Revoke(ticket.id.clone()))
        .await
        .unwrap();
    assert!(active.receive.recv().await.is_none());
    let final_hub = hub(&directory, &state()).await;
    assert!(resume(&final_hub, &ticket).await.is_err());
}

#[tokio::test]
async fn phone_grants_and_disconnect_are_per_device() {
    let directory = tempfile::tempdir().unwrap();
    let public = state();
    let service = hub(&directory, &public).await;
    let (ticket, mut first) = register(&service, "Phone").await;
    let (_, mut second) = register(&service, "Tablet").await;
    assert!(public.borrow().phones.iter().filter(|d| d.online).count() == 2);
    let change = PhoneChange::Edit(ticket.id.clone(), restricted());
    service.change(change).await.unwrap();
    assert!(first.receive.recv().await.is_none());
    let mut renewed = resume(&service, &ticket).await.unwrap();
    check_restricted(renewed.grants);
    denied(&mut renewed, Command::ReadVolume).await;
    let stop = PhoneChange::Disconnect(ticket.id.clone());
    service.change(stop).await.unwrap();
    assert!(renewed.receive.recv().await.is_none());
    denied(&mut second, Command::Stream(true)).await;
    assert!(resume(&service, &ticket).await.is_ok());
}

fn check_restricted(grants: phone_protocol::Grants) {
    assert!(grants.screen);
    assert!(!grants.controls.media);
    assert!(!grants.controls.input);
    assert!(!grants.controls.slides);
}
#[test]
fn phone_input_is_independent_of_screen_and_media_access() {
    use super::super::Action;
    let policy = super::super::permissions(restricted());
    for action in [
        Action::Primary,
        Action::Tap(1, 2),
        Action::Enter,
        Action::NextSlide,
        Action::NextTrack,
        Action::Sleep,
    ] {
        assert!(!policy.allows(&action));
    }
    assert!(policy.allows(&Action::Frame));
    assert!(policy.allows(&Action::Check));
}

fn restricted() -> PhoneGrants {
    PhoneGrants {
        screen: true,
        controls: interprocess_communication::integrations::PhoneControls {
            media: false,
            input: false,
            slides: false,
        },
        ..PhoneGrants::default()
    }
}

fn verify_protected(directory: &tempfile::TempDir, ticket: &Ticket) {
    let sealed = std::fs::read(directory.path().join("paired-phones.dat")).unwrap();
    assert!(
        !sealed
            .windows(ticket.key.len())
            .any(|b| b == ticket.key.as_bytes())
    );
}
async fn reject_other_key(restarted: &Hub, ticket: &Ticket) {
    let mut invalid = ticket.clone();
    invalid.key = "00".repeat(32);
    assert!(resume(restarted, &invalid).await.is_err());
}
