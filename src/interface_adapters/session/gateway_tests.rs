use super::*;
use domain::{
    Observation,
    integrations::{Change, DevicePermission},
    presets::Catalog,
};
use tokio::time::timeout;
const DEADLINE: Duration = Duration::from_secs(3);

struct Fixture {
    scoped: Settings,
    caller: Caller,
    gateway: Gateway,
    settings: watch::Sender<Arc<Settings>>,
    jobs: mpsc::Receiver<ControlJob>,
}

fn fixture() -> Fixture {
    let (scoped, caller) = mcp_settings();
    let (settings, current) = watch::channel(Arc::new(scoped.clone()));
    let (commands, jobs) = mpsc::channel(1);
    let gateway = Gateway::new(setup(current, commands)).unwrap();
    Fixture {
        scoped,
        caller,
        gateway,
        settings,
        jobs,
    }
}

fn mcp_settings() -> (Settings, Caller) {
    let mut scoped = crate::integration_document::from_document(
        &json!({"ui": {"mcp": {"enabled": true, "lan": true}}}),
    );
    let credential = scoped
        .apply(
            Change::CreateMcpConnection("Fixture".into()),
            &crate::entropy::OsEntropy,
        )
        .unwrap()
        .unwrap();
    let caller = Caller::Mcp {
        digest: config::token_digest(&credential).unwrap(),
        peer: peer(scoped.mcp.port),
    };
    (scoped, caller)
}

fn peer(port: u16) -> Peer {
    Peer {
        remote: "192.0.2.2:12345".parse().unwrap(),
        local: format!("192.0.2.1:{port}").parse().unwrap(),
    }
}

fn devices() -> DeviceSnapshot {
    DeviceSnapshot {
        revision: 1,
        profile: None,
        telemetry: Observation::NotImplemented,
        charge_limit: Observation::NotImplemented,
        performance: Observation::NotImplemented,
        microphone_muted: Observation::NotImplemented,
        internal_display_hz: Observation::NotImplemented,
        display_modes: Vec::new(),
        monitors: Vec::new(),
        energy_saver: Observation::NotImplemented,
        vendor_input: domain::shortcuts::InputState::Stopped,
    }
}

fn preferences() -> PreferencePublication {
    PreferencePublication {
        snapshot: interprocess_communication::preferences::project_document(
            &json!({"schema": 1, "revision": 0, "ui": {}}),
        )
        .unwrap(),
        save_failed: false,
        presets: Arc::default(),
        catalog: Arc::default(),
        active_presets: Arc::default(),
    }
}

fn test_link() -> Link {
    Link {
        ip: "192.0.2.1".parse().unwrap(),
        prefix_length: 24,
        mac: None,
    }
}

fn setup(settings: watch::Receiver<Arc<Settings>>, commands: mpsc::Sender<ControlJob>) -> Setup {
    Setup {
        build: test_build(),
        device: test_device(),
        gate: PairingGate::default(),
        settings,
        projected: watch::channel(Projection::default()).1,
        devices: watch::channel(devices()).1,
        preferences: watch::channel(preferences()).1,
        nfc: None,
        links: watch::channel(vec![test_link()]).1,
        commands,
        updates: mpsc::channel(1).0,
        invalidate: mpsc::channel(1).0,
    }
}

fn test_build() -> BuildIdentity {
    BuildIdentity {
        version: "1.2.11".into(),
        build: "gtest".into(),
    }
}

fn test_device() -> Device {
    Device {
        id: "fixture".into(),
        name: "Fixture".into(),
    }
}

#[tokio::test]
async fn disabling_lan_invalidates_a_queued_action_with_a_valid_token() {
    let mut test = fixture();
    let request = lock(test.gateway.clone(), test.caller.clone());
    let queued = test.job().await;
    assert_eq!(queued.command, Control::Lock);
    let authorized = queued.authorized.unwrap();
    assert!(authorized());

    test.scoped
        .apply(Change::McpLan(false), &crate::entropy::OsEntropy)
        .unwrap();
    test.settings.send_replace(Arc::new(test.scoped));
    assert!(!authorized());
    queued.complete.send(Outcome::Denied).unwrap();
    check_denial(request).await;
}

async fn check_denial(request: tokio::task::JoinHandle<Outcome>) {
    assert_eq!(
        timeout(DEADLINE, request).await.unwrap().unwrap(),
        Outcome::Denied
    );
}

fn with_preset(gateway: &mut Gateway) -> (Control, watch::Sender<PreferencePublication>) {
    let catalog = Catalog {
        performance: true,
        energy_saver: true,
        ..Default::default()
    };
    let preset = catalog.starter();
    let choice = Control::Preset {
        preset_id: preset.id.clone(),
        button_id: "economy".into(),
    };
    let mut publication = gateway.preferences.borrow().clone();
    publication.catalog = Arc::new(catalog);
    publication.presets = Arc::new(vec![preset]);
    let (preferences, current) = watch::channel(publication);
    gateway.preferences = current;
    (choice, preferences)
}

impl Fixture {
    fn home_assistant(&mut self) {
        let digest = config::token_digest(&crate::entropy::credential().unwrap()).unwrap();
        let listener = &mut self.scoped.home_assistant;
        listener.enabled = true;
        listener.permissions.devices = Permissions::DEFAULT_DEVICES;
        listener
            .add_home(digest.clone(), &crate::entropy::OsEntropy)
            .unwrap();
        self.caller = Caller::HomeAssistant {
            digest,
            peer: peer(listener.port),
        };
        self.settings.send_replace(Arc::new(self.scoped.clone()));
    }

    fn allow_saver(&mut self) {
        self.scoped.home_assistant.tokens[0]
            .connection
            .permissions
            .set_device(DevicePermission::EnergySaver, true);
        self.settings.send_replace(Arc::new(self.scoped.clone()));
    }

    fn revoke(&mut self) {
        let connection = self.scoped.public().mcp_connections[0].id.clone();
        self.scoped
            .apply(
                Change::DeleteMcpConnection(connection),
                &crate::entropy::OsEntropy,
            )
            .unwrap();
        self.settings.send_replace(Arc::new(self.scoped.clone()));
    }

    async fn job(&mut self) -> ControlJob {
        timeout(DEADLINE, self.jobs.recv()).await.unwrap().unwrap()
    }

    async fn check_saver_denied(&mut self, choice: Control) {
        let caller = self.caller.clone();
        let outcome = self
            .gateway
            .control(caller, None, "no-saver".into(), choice)
            .await;
        assert_eq!(outcome, Outcome::Denied);
        assert!(self.jobs.try_recv().is_err());
    }
}

#[tokio::test]
async fn home_assistant_preset_requires_each_grant_and_rejects_a_stale_plan() {
    let mut test = fixture();
    test.home_assistant();
    let (choice, preferences) = with_preset(&mut test.gateway);
    test.check_saver_denied(choice.clone()).await;
    test.allow_saver();
    let gateway = test.gateway.clone();
    let caller = test.caller.clone();
    let request =
        tokio::spawn(async move { gateway.control(caller, None, "preset".into(), choice).await });
    let queued = test.job().await;
    let authorized = queued.authorized.unwrap();
    assert!(authorized());
    preferences.send_modify(|current| current.snapshot.revision += 1);
    assert!(!authorized());
    queued.complete.send(Outcome::Denied).unwrap();
    check_denial(request).await;
}

#[tokio::test]
async fn retry_joins_the_original_job_and_checks_revocation_before_returning_cached_results() {
    let mut test = fixture();
    let first = lock(test.gateway.clone(), test.caller.clone());
    let queued = test.job().await;
    first.abort();
    let pending_retry = lock(test.gateway.clone(), test.caller.clone());
    queued.complete.send(Outcome::Accepted).unwrap();
    assert_eq!(
        timeout(DEADLINE, pending_retry).await.unwrap().unwrap(),
        Outcome::Accepted
    );
    check_cached(&test.gateway, &test.caller).await;
    assert!(test.jobs.try_recv().is_err());
    test.revoke();
    assert_eq!(
        lock(test.gateway, test.caller).await.unwrap(),
        Outcome::Denied
    );
}

async fn check_cached(gateway: &Gateway, caller: &Caller) {
    assert_eq!(
        lock(gateway.clone(), caller.clone()).await.unwrap(),
        Outcome::Accepted
    );
    assert_eq!(
        gateway
            .control(
                caller.clone(),
                Some("session".into()),
                "1".into(),
                Control::Volume(domain::controls::Percent::new(25).unwrap())
            )
            .await,
        Outcome::Invalid,
    );
}
fn lock(gateway: Gateway, caller: Caller) -> tokio::task::JoinHandle<Outcome> {
    tokio::spawn(async move {
        gateway
            .control(caller, Some("session".into()), "1".into(), Control::Lock)
            .await
    })
}

impl Fixture {
    fn pair_home(&mut self) -> (String, Caller) {
        let secret = crate::entropy::credential().unwrap();
        let digest = config::token_digest(&secret).unwrap();
        let listener = &mut self.scoped.home_assistant;
        listener.enabled = true;
        listener
            .add_home(digest, &crate::entropy::OsEntropy)
            .unwrap();
        let address = peer(listener.port);
        self.settings.send_replace(Arc::new(self.scoped.clone()));
        let caller = self
            .gateway
            .authenticate_home_assistant(&secret, address)
            .ok()
            .unwrap();
        (secret, caller)
    }

    fn change(&mut self, change: Change) {
        self.scoped
            .apply(change, &crate::entropy::OsEntropy)
            .unwrap();
        self.settings.send_replace(Arc::new(self.scoped.clone()));
    }
}

#[tokio::test]
async fn homes_have_independent_live_permissions_and_revocation() {
    let mut f = fixture();
    let (key, first) = f.pair_home();
    let (_, second) = f.pair_home();
    let mut home = f.scoped.public().home_assistant_connections.remove(0);
    let id = home.id.clone();
    home.name = "Apartment".into();
    home.permissions.lock = false;
    f.change(Change::EditHomeAssistantConnection(home));
    assert!(!f.gateway.grant(&first).unwrap().lock);
    assert!(f.gateway.grant(&second).unwrap().lock);
    f.change(Change::DeleteHomeAssistantConnection(id));
    assert!(f.gateway.grant(&first).is_none());
    let address = peer(f.scoped.home_assistant.port);
    let rejected = f.gateway.authenticate_home_assistant(&key, address);
    assert!(rejected.is_err());
    assert!(f.gateway.grant(&second).unwrap().lock);
    assert!(f.gateway.grant(&f.caller).is_some());
}

#[tokio::test]
async fn overlapping_home_sessions_keep_presence_until_the_last_disconnect() {
    let mut f = fixture();
    let (_, first) = f.pair_home();
    let (_, second) = f.pair_home();
    let homes = &f.scoped.home_assistant;
    let id = &homes.tokens[0].connection.id;
    let other = &homes.tokens[1].connection.id;
    let gateway = &f.gateway;
    let active = gateway.home_subscription(&first, "A".into()).await.unwrap();
    let reconnect = gateway.home_subscription(&first, "A".into()).await.unwrap();
    let _other = gateway
        .home_subscription(&second, "B".into())
        .await
        .unwrap();
    drop(active);
    assert!(f.gateway.homes.activity(homes)[id].connected);
    drop(reconnect);
    assert!(!f.gateway.homes.activity(homes)[id].connected);
    assert!(f.gateway.homes.activity(homes)[other].connected);
}
