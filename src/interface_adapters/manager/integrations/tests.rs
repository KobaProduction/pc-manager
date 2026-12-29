use super::*;
use domain::integrations::Change;
use std::sync::mpsc as desktop;
use tokio::sync::{mpsc, watch};
fn admin_state() -> AdminState {
    AdminState {
        settings: domain::integrations::IntegrationSettings::default(),
        addresses: Vec::new(),
        #[cfg(windows)]
        phones: Vec::new(),
        home_assistant_ready: true,
        home_assistant_activity: std::collections::BTreeMap::new(),
        mcp_ready: true,
        mcp_authority: None,
    }
}

fn fixture(section: Section) -> (Integrations, mpsc::Receiver<Work>, desktop::Sender<Event>) {
    let (events, inbox) = desktop::channel();
    let (requests, jobs) = mpsc::channel(1);
    let (pairing_visible, _) = watch::channel(section == Section::HomeAssistant);
    let link = Connection {
        requests,
        pairing_visible,
        events: inbox,
    };
    let mut integrations = Integrations::new(link);
    integrations.state = Some(admin_state());
    integrations.section = Some(section);
    (integrations, jobs, events)
}

fn reply(error: Option<&str>, credential: Option<&str>) -> AdminReply {
    AdminReply {
        state: admin_state(),
        error: error.map(str::to_owned),
        issued_credential: credential.map(str::to_owned),
    }
}
fn send_port(ui: &mut Integrations, jobs: &mut mpsc::Receiver<Work>) {
    let scope = RequestScope::Port(Section::Mcp);
    ui.submit(scope, Work::Change(Change::McpPort(9123)));
    assert!(matches!(
        jobs.try_recv(),
        Ok(Work::Change(Change::McpPort(9123)))
    ));
}
fn accepted_port() -> AdminReply {
    let mut state = admin_state();
    state.settings.mcp_port = 9123;
    AdminReply {
        state,
        error: None,
        issued_credential: None,
    }
}
#[test]
fn rejected_port_can_be_retried_without_retyping() {
    let (mut ui, mut jobs, _) = fixture(Section::Mcp);
    let scope = RequestScope::Port(Section::Mcp);
    ui.mcp_port = Some("9123".into());
    ui.ha_port = Some("9000".into());
    send_port(&mut ui, &mut jobs);
    ui.finish_request(false, Ok(reply(Some("shared-port"), None)));
    assert_eq!(ui.mcp_port.as_deref(), Some("9123"));
    assert_eq!(ui.request_error(scope), Some("shared-port"));
    assert_eq!(
        ui.request_error(RequestScope::Port(Section::HomeAssistant)),
        None
    );
    send_port(&mut ui, &mut jobs);
    ui.finish_request(false, Ok(accepted_port()));
    assert_eq!(ui.state.unwrap().settings.mcp_port, 9123);
    assert_eq!(ui.mcp_port, None);
    assert_eq!(ui.ha_port.as_deref(), Some("9000"));
}

#[test]
fn rejected_name_and_disconnect_keep_the_open_draft() {
    let (mut ui, mut jobs, events) = fixture(Section::Mcp);
    let scope = RequestScope::Dialog(Section::Mcp);
    ui.dialog = Some(Dialog::Create("Имя для проверки".into()));
    let job = || Work::Change(Change::CreateMcpConnection("Имя для проверки".into()));
    ui.submit(scope, job());
    assert!(jobs.try_recv().is_ok());
    ui.finish_request(false, Ok(reply(Some("invalid-connection"), None)));
    assert!(matches!(&ui.dialog, Some(Dialog::Create(name)) if name == "Имя для проверки"));
    assert_eq!(ui.request_error(scope), Some("invalid-connection"));

    ui.submit(scope, job());
    assert!(jobs.try_recv().is_ok());
    assert!(events.send(Event::Offline).is_ok());
    ui.receive();
    assert!(matches!(&ui.dialog, Some(Dialog::Create(name)) if name == "Имя для проверки"));
    assert_eq!(ui.request_error(scope), Some("unavailable"));
    assert!(ui.pending.is_none());
}

#[test]
fn pairing_error_stays_in_dialog_and_success_replaces_code() {
    let (mut ui, mut jobs, _) = fixture(Section::HomeAssistant);
    let scope = RequestScope::Dialog(Section::HomeAssistant);
    ui.dialog = Some(Dialog::Pairing(Some("previous fixture".into())));
    ui.submit(scope, Work::PairingCode);
    assert!(matches!(jobs.try_recv(), Ok(Work::PairingCode)));
    ui.finish_request(true, Err(io::Error::other("fixture failure")));
    assert!(matches!(&ui.dialog, Some(Dialog::Pairing(Some(code))) if code == "previous fixture"));
    assert_eq!(ui.request_error(scope), Some("unavailable"));

    ui.submit(scope, Work::PairingCode);
    ui.finish_request(true, Ok(reply(None, Some("new fixture"))));
    assert!(matches!(&ui.dialog, Some(Dialog::Pairing(Some(code))) if code == "new fixture"));
    assert_eq!(ui.request_error(scope), None);
}

fn switch_to_hidden_ha(ui: &mut Integrations) {
    ui.select(Some(Section::HomeAssistant), true);
    assert!(*ui.link.pairing_visible.borrow());
    ui.select(Some(Section::HomeAssistant), false);
    assert!(!*ui.link.pairing_visible.borrow());
}

#[test]
fn mcp_receipt_survives_minimize_and_other_pages() {
    let (mut ui, mut jobs, _) = fixture(Section::Mcp);
    let scope = RequestScope::Dialog(Section::Mcp);
    ui.dialog = Some(Dialog::Create("Test connection".into()));
    let create = Change::CreateMcpConnection("Test connection".into());
    ui.submit(scope, Work::Change(create));
    assert!(jobs.try_recv().is_ok());
    ui.select(Some(Section::Mcp), false);
    assert!(matches!(ui.dialog, Some(Dialog::Create(_))));
    assert!(ui.pending == Some(scope));
    switch_to_hidden_ha(&mut ui);
    ui.finish_request(false, Ok(reply(None, Some("fixture receipt"))));
    assert!(ui.dialog.is_none());
    ui.select(Some(Section::Mcp), true);
    assert!(
        matches!(&ui.dialog, Some(Dialog::Credential(receipt)) if receipt == "fixture receipt")
    );
    assert!(ui.mcp_receipt.is_none());
    assert!(!*ui.link.pairing_visible.borrow());
}

#[test]
fn minimizing_does_not_detach_home_assistant_permission_acknowledgement() {
    let (mut ui, mut jobs, _) = fixture(Section::HomeAssistant);
    let scope = RequestScope::Dialog(Section::HomeAssistant);
    let values = admin_state().settings.home_assistant_permissions;
    ui.dialog = Some(Dialog::Permissions(PermissionEdit {
        section: Section::HomeAssistant,
        connection: None,
        values,
    }));
    ui.submit(
        scope,
        Work::Change(Change::HomeAssistantPermissions(values)),
    );
    assert!(jobs.try_recv().is_ok());
    ui.select(Some(Section::HomeAssistant), false);
    assert!(!*ui.link.pairing_visible.borrow());
    assert!(ui.pending == Some(scope));
    ui.finish_request(false, Ok(reply(None, None)));
    assert!(ui.dialog.is_none());
}

#[test]
fn hiding_page_discards_late_pairing_code_even_if_reopened() {
    let (mut ui, mut jobs, _) = fixture(Section::HomeAssistant);
    ui.dialog = Some(Dialog::Pairing(Some("old".into())));
    ui.submit(
        RequestScope::Dialog(Section::HomeAssistant),
        Work::PairingCode,
    );
    assert!(matches!(jobs.try_recv(), Ok(Work::PairingCode)));
    ui.select(Some(Section::HomeAssistant), false);
    ui.select(Some(Section::HomeAssistant), true);
    ui.finish_request(true, Ok(reply(None, Some("expired"))));
    assert!(matches!(ui.dialog, Some(Dialog::Pairing(None))));
    assert!(ui.pending.is_none());
}

#[test]
fn offline_draft_does_not_wait_for_a_discarded_command() {
    let (mut ui, mut jobs, events) = fixture(Section::Mcp);
    let scope = RequestScope::Port(Section::Mcp);
    ui.mcp_port = Some("9123".into());
    events.send(Event::Offline).unwrap();
    ui.receive();
    ui.submit(scope, Work::Change(Change::McpPort(9123)));
    assert!(ui.pending.is_none());
    assert!(jobs.try_recv().is_err());
    assert_eq!(ui.request_error(scope), Some("unavailable"));
    events.send(Event::Updated(admin_state())).unwrap();
    ui.receive();
    send_port(&mut ui, &mut jobs);
    assert!(ui.request_error(scope).is_none());
}

#[test]
fn paired_home_dismisses_the_used_code_and_opens_its_own_settings() {
    let (mut ui, _, events) = fixture(Section::HomeAssistant);
    ui.dialog = Some(Dialog::Pairing(Some("fixture".into())));
    let mut current = admin_state();
    current.settings.home_assistant_connections = vec![ClientConnection {
        name: "Home".into(),
        id: "1".repeat(32),
        permissions: Permissions::DEFAULT_CONNECTION,
    }];
    events.send(Event::Updated(current)).unwrap();
    ui.receive();
    assert!(ui.dialog.is_none());
    assert!(ui.open_preview(Section::HomeAssistant, Preview::Permissions));
    let Some(Dialog::Permissions(edit)) = ui.dialog else {
        panic!()
    };
    assert!(edit.section == Section::HomeAssistant);
    assert_eq!(edit.connection.unwrap().name, "Home");
}
