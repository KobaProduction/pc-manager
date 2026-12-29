use super::{
    Gateway,
    config::{self, Settings},
    interfaces,
    listener::Listener,
    mcp, mdns, tls, websocket,
};
use interprocess_communication::integrations::AdminState;
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::watch,
    task::JoinHandle,
    time::{MissedTickBehavior, interval},
};

#[derive(Default)]
struct Endpoints {
    home_assistant: Option<ActiveHomeAssistant>,
    mcp: Option<ActiveMcp>,
}

struct ActiveHomeAssistant {
    listener: Listener,
    port: u16,
    discovery: JoinHandle<()>,
    links: Vec<interfaces::Link>,
}

impl Drop for ActiveHomeAssistant {
    fn drop(&mut self) {
        self.discovery.abort();
    }
}

struct ActiveMcp {
    listener: Listener,
    port: u16,
    lan: bool,
    addresses: Vec<Ipv4Addr>,
    authority: Option<String>,
}

pub(super) async fn run(
    mut gateway: Gateway,
    public: watch::Sender<Arc<AdminState>>,
    links: watch::Sender<Vec<interfaces::Link>>,
    directory: PathBuf,
) -> io::Result<()> {
    let mut activity = gateway.homes.subscribe();
    let mut schedule = interval(Duration::from_secs(10));
    schedule.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut endpoints = Endpoints::default();
    loop {
        tokio::select! {
            event = activity.changed() => {
                event.map_err(io::Error::other)?;
                let settings = gateway.settings.borrow();
                publish(&public, endpoints.state(&settings, &links.borrow(), &gateway.homes));
                continue;
            },
            changed = gateway.settings.changed() => changed.map_err(io::Error::other)?,
            _ = schedule.tick() => {}
        }
        let state = endpoints.refresh(&mut gateway, &links, &directory).await?;
        publish(&public, state);
    }
}

async fn observe_links(
    links: &watch::Sender<Vec<interfaces::Link>>,
) -> io::Result<Vec<interfaces::Link>> {
    let observed = tokio::task::spawn_blocking(interfaces::links)
        .await
        .map_err(io::Error::other)?
        .unwrap_or_default();
    if *links.borrow() != observed {
        links.send_replace(observed.clone());
    }
    Ok(observed)
}

fn publish(public: &watch::Sender<Arc<AdminState>>, observed: AdminState) {
    public.send_if_modified(|previous| {
        #[cfg(windows)]
        let observed = AdminState {
            phones: previous.phones.clone(),
            ..observed
        };
        if **previous == observed {
            return false;
        }
        *previous = Arc::new(observed);
        true
    });
}

impl ActiveHomeAssistant {
    fn update_discovery(&mut self, gateway: &Gateway, links: &[interfaces::Link]) {
        if self.links != links || self.discovery.is_finished() {
            self.discovery.abort();
            self.links = links.to_vec();
            self.discovery = spawn_discovery(gateway, self.port, links);
        }
    }
}

impl ActiveMcp {
    fn matches(&self, settings: &config::Listener, addresses: &[Ipv4Addr]) -> bool {
        self.listener.running()
            && self.port == settings.port
            && self.lan == settings.lan
            && self.addresses == addresses
    }
}

impl Endpoints {
    async fn refresh(
        &mut self,
        gateway: &mut Gateway,
        links: &watch::Sender<Vec<interfaces::Link>>,
        directory: &Path,
    ) -> io::Result<AdminState> {
        let settings = gateway.settings.borrow_and_update().clone();
        let observed = observe_links(links).await?;
        self.reconcile(gateway, &settings, directory, &observed)
            .await;
        Ok(self.state(&settings, &observed, &gateway.homes))
    }

    async fn reconcile(
        &mut self,
        gateway: &Gateway,
        settings: &Settings,
        directory: &Path,
        links: &[interfaces::Link],
    ) {
        self.home_assistant(gateway, &settings.home_assistant, directory, links)
            .await;
        self.mcp(gateway, &settings.mcp, directory, links).await;
    }

    fn state(
        &self,
        settings: &Settings,
        links: &[interfaces::Link],
        homes: &super::presence::Homes,
    ) -> AdminState {
        let ha = self.home_assistant.as_ref();
        let mcp = self.mcp.as_ref();
        AdminState {
            settings: settings.public(),
            home_assistant_activity: homes.activity(&settings.home_assistant),
            addresses: display_addresses(links),
            #[cfg(windows)]
            phones: Vec::new(),
            home_assistant_ready: ha.is_some_and(|active| active.listener.running()),
            mcp_ready: mcp.is_some_and(|active| active.listener.running()),
            mcp_authority: mcp.and_then(|active| active.authority.clone()),
        }
    }

    async fn home_assistant(
        &mut self,
        gateway: &Gateway,
        settings: &config::Listener,
        directory: &Path,
        links: &[interfaces::Link],
    ) {
        if settings.enabled
            && let Some(active) = &mut self.home_assistant
            && active.listener.running()
            && active.port == settings.port
        {
            active.update_discovery(gateway, links);
            return;
        }
        gateway.fingerprint(None);
        if let Some(mut previous) = self.home_assistant.take() {
            previous.discovery.abort();
            previous.listener.stop().await;
        }
        if settings.enabled {
            self.start_home_assistant(gateway, settings, directory, links)
                .await;
        }
    }

    async fn start_home_assistant(
        &mut self,
        gateway: &Gateway,
        settings: &config::Listener,
        directory: &Path,
        links: &[interfaces::Link],
    ) {
        let result = start_home_assistant(gateway, settings, directory, links).await;
        match result {
            Ok((active, fingerprint)) => {
                gateway.fingerprint(Some(fingerprint));
                self.home_assistant = Some(active);
            }
            Err(error) => eprintln!("Koba Home Assistant listener: {error}"),
        }
    }

    async fn mcp(
        &mut self,
        gateway: &Gateway,
        settings: &config::Listener,
        directory: &Path,
        links: &[interfaces::Link],
    ) {
        let addresses = lan_addresses(settings, links);
        let current = self.mcp.as_ref();
        if settings.enabled && current.is_some_and(|host| host.matches(settings, &addresses)) {
            return;
        }
        if let Some(mut previous) = self.mcp.take() {
            previous.listener.stop().await;
        }
        if !settings.enabled {
            return;
        }
        match start_mcp(gateway, settings, directory, addresses).await {
            Ok(active) => self.mcp = Some(active),
            Err(error) => eprintln!("Koba MCP listener: {error}"),
        }
    }
}

// Prefer routed adapters over host-only virtual networks in the UI.
// Keep listener and discovery order unchanged.
fn display_addresses(links: &[interfaces::Link]) -> Vec<String> {
    let mut sorted = links.to_vec();
    sorted.sort_by_key(|link| !link.has_gateway);
    sorted.iter().map(|link| link.ip.to_string()).collect()
}

fn lan_addresses(settings: &config::Listener, links: &[interfaces::Link]) -> Vec<Ipv4Addr> {
    if settings.lan {
        links.iter().map(|link| link.ip).collect()
    } else {
        Vec::new()
    }
}

async fn start_home_assistant(
    gateway: &Gateway,
    settings: &config::Listener,
    directory: &Path,
    links: &[interfaces::Link],
) -> io::Result<(ActiveHomeAssistant, String)> {
    let path = directory.to_owned();
    let identity = tokio::task::spawn_blocking(move || tls::home_assistant(&path))
        .await
        .map_err(io::Error::other)??;
    let address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, settings.port));
    let listener = Listener::start(
        address,
        websocket::router(gateway.clone()),
        Some(identity.config),
    )
    .await?;
    let active = ActiveHomeAssistant {
        listener,
        port: settings.port,
        discovery: spawn_discovery(gateway, settings.port, links),
        links: links.to_vec(),
    };
    Ok((active, identity.fingerprint))
}

async fn start_mcp(
    gateway: &Gateway,
    settings: &config::Listener,
    directory: &Path,
    addresses: Vec<Ipv4Addr>,
) -> io::Result<ActiveMcp> {
    let identity = mcp_identity(settings, directory, &addresses).await?;
    let (tls, authority) = identity.map_or((None, None), |identity| {
        (Some(identity.config), identity.authority_pem)
    });
    let scope = if settings.lan {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    let address = SocketAddr::from((scope, settings.port));
    let listener = Listener::start(address, mcp::router(gateway.clone()), tls).await?;
    Ok(ActiveMcp {
        listener,
        port: settings.port,
        lan: settings.lan,
        addresses,
        authority,
    })
}

async fn mcp_identity(
    settings: &config::Listener,
    directory: &Path,
    addresses: &[Ipv4Addr],
) -> io::Result<Option<tls::TlsIdentity>> {
    if !settings.lan {
        return Ok(None);
    }
    let ips = addresses.to_vec();
    let path = directory.to_owned();
    tokio::task::spawn_blocking(move || tls::mcp(&path, &ips))
        .await
        .map_err(io::Error::other)?
        .map(Some)
}

fn spawn_discovery(gateway: &Gateway, port: u16, addresses: &[interfaces::Link]) -> JoinHandle<()> {
    tokio::spawn(mdns::publish(
        gateway.device.clone(),
        port,
        addresses.to_vec(),
        gateway.gate.subscribe(),
        gateway.settings.clone(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phone_prefers_routed_interfaces_without_losing_manual_options() {
        let local = interfaces::Link::new("192.168.56.1".parse().unwrap(), 24, None).unwrap();
        let mut wifi = interfaces::Link::new("192.168.10.2".parse().unwrap(), 24, None).unwrap();
        wifi.has_gateway = true;
        let links = [local, wifi];
        assert_eq!(display_addresses(&links), ["192.168.10.2", "192.168.56.1"]);
        assert_eq!(display_addresses(&[local]), ["192.168.56.1"]);
    }
}
