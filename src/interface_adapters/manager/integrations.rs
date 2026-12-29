use crate::integration_worker::{self, Connection, Event, Work};
use crate::presentation::{Locale, dialog};
use domain::integrations::{Change, ClientConnection, Permissions};
use eframe::egui::{self, Context, Ui};
use feedback::admin_error;
use interprocess_communication::integrations::{AdminReply, AdminState, IntegrationClient};
use std::io;

#[path = "integrations/dialogs.rs"]
mod dialogs;
#[path = "integrations/feedback.rs"]
mod feedback;
#[path = "integrations/fields.rs"]
mod fields;
#[path = "integrations/panel.rs"]
mod panel;
#[cfg(windows)]
#[path = "integrations/phones.rs"]
mod phones;
#[cfg(windows)]
pub(crate) use phones::permissions as phone_permissions;
#[cfg(test)]
#[path = "integrations/tests.rs"]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    HomeAssistant,
    Mcp,
}

#[derive(Clone, Copy)]
pub(crate) enum Preview {
    Addresses,
    Pairing,
    Permissions,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Self::HomeAssistant => "Home Assistant",
            Self::Mcp => "MCP",
        }
    }
}

pub struct Integrations {
    link: Connection,
    section: Option<Section>,

    state: Option<AdminState>,
    error: Option<(RequestScope, String)>,
    pending: Option<RequestScope>,
    disconnected: bool,
    ha_port: Option<String>,
    mcp_port: Option<String>,
    dialog: Option<Dialog>,
    mcp_receipt: Option<String>,
    #[cfg(windows)]
    phone_edit: Option<phones::Edit>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RequestScope {
    #[cfg(windows)]
    Phone,
    Page(Section),
    Port(Section),
    Dialog(Section),
}

enum Dialog {
    Addresses(Section),
    Credential(String),
    Pairing(Option<String>),
    Permissions(PermissionEdit),
    Create(String),
    ConfirmMode(bool),
    ChangeToken(ClientConnection, TokenAction),
}

#[derive(Clone, Copy)]
enum TokenAction {
    Rotate,
    Revoke(Section),
}

struct PermissionEdit {
    section: Section,
    connection: Option<ClientConnection>,
    values: Permissions,
}

impl Section {
    fn clients(self, state: &AdminState) -> &[ClientConnection] {
        match self {
            Self::HomeAssistant => &state.settings.home_assistant_connections,
            Self::Mcp => &state.settings.mcp_connections,
        }
    }
}

impl Dialog {
    fn permissions(connection: &ClientConnection, section: Section) -> Self {
        Self::Permissions(PermissionEdit {
            section,
            connection: Some(connection.clone()),
            values: connection.permissions,
        })
    }
}
impl Integrations {
    pub fn connect(channel: IntegrationClient, context: Context) -> io::Result<Self> {
        integration_worker::connect(channel, move || context.request_repaint()).map(Self::new)
    }
    fn new(link: Connection) -> Self {
        Self {
            link,
            section: None,
            state: None,
            error: None,
            pending: None,
            disconnected: false,
            ha_port: None,
            mcp_port: None,
            dialog: None,
            mcp_receipt: None,
            #[cfg(windows)]
            phone_edit: None,
        }
    }

    pub fn select(&mut self, current: Option<Section>, visible: bool) {
        self.pairing_visibility(visible && current == Some(Section::HomeAssistant));
        if self.section == current {
            return;
        }
        self.section = current;
        if let Some(Dialog::Credential(receipt)) = self.dialog.take() {
            self.mcp_receipt = Some(receipt);
        }
        if current == Some(Section::Mcp) {
            self.dialog = self.mcp_receipt.take().map(Dialog::Credential);
        }
        if matches!(self.error, Some((RequestScope::Dialog(_), _))) {
            self.error = None;
        }
    }

    fn pairing_visibility(&mut self, visible: bool) {
        let changed = self.link.pairing_visible.send_if_modified(|previous| {
            let changed = *previous != visible;
            *previous = visible;
            changed
        });
        if changed
            && !visible
            && let Some(Dialog::Pairing(code)) = &mut self.dialog
        {
            *code = None;
            if let Some(RequestScope::Dialog(Section::HomeAssistant)) = self.pending {
                self.pending = Some(RequestScope::Page(Section::HomeAssistant));
            }
        }
    }

    #[cfg(windows)]
    pub(crate) fn phone_addresses(&mut self) -> Vec<std::net::Ipv4Addr> {
        self.receive();
        self.state
            .iter()
            .flat_map(|state| &state.addresses)
            .filter_map(|s| s.parse::<std::net::Ipv4Addr>().ok())
            .filter(std::net::Ipv4Addr::is_private)
            .collect()
    }

    pub(crate) fn has_state(&self) -> bool {
        self.state.is_some()
    }

    pub(crate) fn open_preview(&mut self, section: Section, preview: Preview) -> bool {
        self.receive();
        let Some(state) = &self.state else {
            return false;
        };
        self.dialog = Some(match preview {
            Preview::Addresses => Dialog::Addresses(section),
            Preview::Pairing => Dialog::Pairing(None),
            Preview::Permissions => {
                let clients = section.clients(state);
                let Some(connection) = clients.first() else {
                    return false;
                };
                Dialog::permissions(connection, section)
            }
        });
        true
    }

    fn receive(&mut self) {
        while let Ok(event) = self.link.events.try_recv() {
            match event {
                Event::Updated(state) => {
                    if matches!(self.dialog, Some(Dialog::Pairing(Some(_))))
                        && self.state.as_ref().is_some_and(|previous| {
                            previous.settings.home_assistant_connections.len()
                                < state.settings.home_assistant_connections.len()
                        })
                    {
                        self.dialog = None;
                    }
                    self.state = Some(state);
                    self.disconnected = false;
                }
                Event::Complete { pairing, result } => self.finish_request(pairing, result),
                Event::Offline => self.offline(),
            }
        }
    }

    fn offline(&mut self) {
        self.state = None;
        self.disconnected = true;
        if let Some(Dialog::Pairing(code)) = &mut self.dialog {
            *code = None;
        }
        if let Some(scope) = self.pending.take() {
            self.error = Some((scope, "unavailable".into()));
        }
    }

    fn feedback_scope(&self, scope: RequestScope) -> RequestScope {
        match scope {
            RequestScope::Dialog(owner) if self.section != Some(owner) || self.dialog.is_none() => {
                RequestScope::Page(owner)
            }
            _ => scope,
        }
    }

    fn finish_request(&mut self, pairing: bool, result: io::Result<AdminReply>) {
        let Some(scope) = self.pending.take() else {
            return;
        };
        let feedback = self.feedback_scope(scope);
        let Ok(reply) = result else {
            self.error = Some((feedback, "unavailable".into()));
            return;
        };
        self.state = Some(reply.state);
        if let Some(error) = reply.error {
            self.error = Some((feedback, error));
            return;
        }
        self.completed(scope, pairing, reply.issued_credential);
    }

    fn completed(&mut self, scope: RequestScope, pairing: bool, credential: Option<String>) {
        match scope {
            RequestScope::Port(Section::HomeAssistant) => self.ha_port = None,
            RequestScope::Port(Section::Mcp) => self.mcp_port = None,
            RequestScope::Dialog(section) => self.finish_dialog(section, pairing, credential),
            _ => {}
        }
    }

    fn finish_dialog(&mut self, section: Section, pairing: bool, credential: Option<String>) {
        if section == Section::Mcp
            && let Some(credential) = credential
        {
            if self.section == Some(section) {
                self.dialog = Some(Dialog::Credential(credential));
            } else {
                self.mcp_receipt = Some(credential);
            }
            return;
        }
        if self.section != Some(section) {
            return;
        }
        self.finish_visible_dialog(section, pairing, credential);
    }
    fn finish_visible_dialog(
        &mut self,
        section: Section,
        pairing: bool,
        credential: Option<String>,
    ) {
        if pairing && matches!(self.dialog, Some(Dialog::Pairing(_))) {
            if let Some(credential) = credential {
                self.dialog = Some(Dialog::Pairing(Some(credential)));
            } else {
                self.error = Some((RequestScope::Dialog(section), "pairing-closed".into()));
            }
        } else if !pairing {
            self.dialog = None;
        }
    }

    fn submit(&mut self, scope: RequestScope, job: Work) {
        if self.pending.is_some() {
            return;
        }
        if self.state.is_some() && self.link.requests.try_send(job).is_ok() {
            self.pending = Some(scope);
            self.error = None;
        } else {
            self.error = Some((scope, "unavailable".into()));
        }
    }

    fn request_error(&self, scope: RequestScope) -> Option<&str> {
        self.error
            .as_ref()
            .filter(|(owner, _)| *owner == scope)
            .map(|(_, error)| error.as_str())
    }

    fn feedback(&self, ui: &mut Ui, locale: Locale, scope: RequestScope) {
        if let Some(error) = self.request_error(scope) {
            error_label(ui, admin_error(locale, error));
        }
    }

    fn clear_error(&mut self, scope: RequestScope) {
        if self.request_error(scope).is_some() {
            self.error = None;
        }
    }
}

fn lock_pending(ui: &mut Ui, busy: bool) {
    if busy {
        ui.visuals_mut().disabled_alpha = 1.0;
        ui.disable();
    }
}

fn progress_slot(ui: &mut Ui, busy: bool) {
    let (slot, _) = ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::hover());
    if busy {
        egui::Spinner::new().paint_at(ui, slot.shrink(2.0));
    }
}

fn error_label(ui: &mut Ui, error: &str) {
    ui.add(egui::Label::new(egui::RichText::new(error).color(ui.visuals().error_fg_color)).wrap());
}
fn authentication(locale: Locale, anonymous: bool) -> &'static str {
    if anonymous {
        locale.text("No authentication", "Без аутентификации")
    } else {
        "Bearer token"
    }
}
