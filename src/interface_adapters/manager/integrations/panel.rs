use super::fields::{PortAction, authentication_label, edit_port, integration_row};
use super::{
    AdminState, Change, ClientConnection, Dialog, Integrations, Locale, PermissionEdit,
    RequestScope, Section, TokenAction, Work, authentication, lock_pending, progress_slot,
};
use crate::presentation::{device_card, page_header};
use eframe::egui::{self, Ui};

impl Section {
    fn change_port(self, port: u16) -> Change {
        match self {
            Self::HomeAssistant => Change::HomeAssistantPort(port),
            Self::Mcp => Change::McpPort(port),
        }
    }

    fn enabled(self, state: &AdminState) -> bool {
        let settings = &state.settings;
        match self {
            Self::HomeAssistant => settings.home_assistant_enabled,
            Self::Mcp => settings.mcp_enabled,
        }
    }
}

impl Integrations {
    fn session_status(&self, ui: &mut Ui, locale: Locale) {
        ui.label(if self.disconnected {
            locale.text("Session unavailable", "Сеанс недоступен")
        } else {
            locale.text("Connecting to the session…", "Подключение к сеансу…")
        });
    }
    pub fn show(&mut self, ui: &mut Ui, locale: Locale, section: Section) {
        self.receive();
        page_header(ui, section.label(), |ui| {
            let enabled = self
                .state
                .as_ref()
                .is_some_and(|state| section.enabled(state));
            let caption = locale.text("Connection addresses", "Адреса подключения");
            if enabled && ui.button(caption).clicked() {
                self.clear_error(RequestScope::Dialog(section));
                self.dialog = Some(Dialog::Addresses(section));
            }
            progress_slot(
                ui,
                matches!(self.pending, Some(RequestScope::Page(owner) | RequestScope::Port(owner)) if owner == section),
            );
        });
        device_card(ui, |ui| self.panel(ui, locale, section));
    }
    fn panel(&mut self, ui: &mut Ui, locale: Locale, section: Section) {
        let Some(state) = self.state.clone() else {
            self.session_status(ui, locale);
            self.show_dialog(ui.ctx(), locale, section, None);
            return;
        };
        ui.scope(|ui| {
            lock_pending(ui, self.pending.is_some());
            let enabled = section.enabled(&state);
            self.enable(ui, locale, section, enabled);
            if enabled {
                self.connection_settings(ui, locale, section, &state);
            }
        });
        self.feedback(ui, locale, RequestScope::Page(section));
        self.show_dialog(ui.ctx(), locale, section, Some(&state));
    }

    fn enable(&mut self, ui: &mut Ui, locale: Locale, section: Section, mut active: bool) {
        if ui
            .checkbox(
                &mut active,
                locale.text("Enable integration", "Включить интеграцию"),
            )
            .changed()
        {
            let change = match section {
                Section::HomeAssistant => Change::EnableHomeAssistant(active),
                Section::Mcp => Change::EnableMcp(active),
            };
            self.submit(RequestScope::Page(section), Work::Change(change));
        }
    }

    fn connection_settings(
        &mut self,
        ui: &mut Ui,
        locale: Locale,
        section: Section,
        state: &AdminState,
    ) {
        self.port(ui, locale, section, state);
        match section {
            Section::HomeAssistant => self.home_assistant(ui, locale, state),
            Section::Mcp => self.mcp(ui, locale, state),
        }
    }

    fn port(&mut self, ui: &mut Ui, locale: Locale, section: Section, state: &AdminState) {
        let settings = &state.settings;
        let (port, draft) = match section {
            Section::HomeAssistant => (settings.home_assistant_port, &mut self.ha_port),
            Section::Mcp => (settings.mcp_port, &mut self.mcp_port),
        };
        let scope = RequestScope::Port(section);
        match edit_port(ui, locale, port, draft) {
            PortAction::Apply(port) => self.submit(scope, Work::Change(section.change_port(port))),
            PortAction::Edited => self.clear_error(scope),
            PortAction::Idle => {}
        }
        self.feedback(ui, locale, scope);
    }

    fn home_assistant(&mut self, ui: &mut Ui, locale: Locale, state: &AdminState) {
        ui.separator();
        ui.strong(locale.text("Connections", "Подключения"));
        for home in &state.settings.home_assistant_connections {
            self.connection_row(ui, locale, home, Section::HomeAssistant);
        }
        pairing_hint(ui, locale, state.home_assistant_ready);
        ui.horizontal_wrapped(|ui| self.add_home_actions(ui, locale, state));
    }

    fn add_home_actions(&mut self, ui: &mut Ui, locale: Locale, state: &AdminState) {
        let pairing = egui::Button::new(locale.text("Add connection", "Добавить подключение"));
        let ready = state.home_assistant_ready;
        if ui.add_enabled(ready, pairing).clicked() {
            self.dialog = Some(Dialog::Pairing(None));
        }
        let label = locale.text("Default permissions", "Права по умолчанию");
        if ui.button(label).clicked() {
            self.dialog = Some(Dialog::Permissions(PermissionEdit {
                section: Section::HomeAssistant,
                connection: None,
                values: state.settings.home_assistant_permissions,
            }));
        }
    }

    fn mcp(&mut self, ui: &mut Ui, locale: Locale, state: &AdminState) {
        let settings = &state.settings;
        self.network(ui, locale, state);
        self.authentication_mode(ui, locale, settings.mcp_authentication.anonymous());
        if !state.mcp_ready {
            ui.weak(locale.text(
                "MCP is not ready to accept connections.",
                "MCP пока не принимает подключения.",
            ));
        }
        if settings.mcp_authentication.anonymous() {
            ui.weak(locale.text(
                "Local read-only access.",
                "Локальный доступ только для чтения.",
            ));
            return;
        }
        self.clients(ui, locale, &settings.mcp_connections);
    }

    fn network(&mut self, ui: &mut Ui, locale: Locale, state: &AdminState) {
        let settings = &state.settings;
        let label = locale.text(
            "Allow access from the local network",
            "Разрешить доступ из локальной сети",
        );
        let mut lan = settings.mcp_lan;
        let toggle = egui::Checkbox::new(&mut lan, label);
        if ui
            .add_enabled(!settings.mcp_authentication.anonymous(), toggle)
            .changed()
        {
            self.submit(
                RequestScope::Page(Section::Mcp),
                Work::Change(Change::McpLan(lan)),
            );
        }
    }

    fn authentication_mode(&mut self, ui: &mut Ui, locale: Locale, anonymous: bool) {
        integration_row(ui, locale, authentication_label(locale), |ui, label| {
            egui::ComboBox::from_id_salt("mcp-authentication")
                .selected_text(authentication(locale, anonymous))
                .show_ui(ui, |ui| {
                    for mode in [false, true] {
                        let choice =
                            ui.selectable_label(anonymous == mode, authentication(locale, mode));
                        if choice.clicked() && mode != anonymous {
                            self.dialog = Some(Dialog::ConfirmMode(mode));
                        }
                    }
                })
                .response
                .labelled_by(label);
        });
    }

    fn clients(&mut self, ui: &mut Ui, locale: Locale, connections: &[ClientConnection]) {
        ui.separator();
        ui.strong(locale.text("Client connections", "Подключения клиентов"));
        for connection in connections {
            self.connection_row(ui, locale, connection, Section::Mcp);
        }
        if ui
            .button(locale.text("Create connection", "Создать подключение"))
            .clicked()
        {
            self.dialog = Some(Dialog::Create(String::new()));
        }
    }

    fn connection_row(
        &mut self,
        ui: &mut Ui,
        locale: Locale,
        connection: &ClientConnection,
        section: Section,
    ) {
        let activity = self
            .state
            .as_ref()
            .and_then(|state| state.home_assistant_activity.get(&connection.id))
            .filter(|_| section == Section::HomeAssistant)
            .cloned();
        session_row(
            ui,
            (section.label(), &connection.id),
            &connection.name,
            |ui| {
                if let Some(activity) = &activity {
                    home_status(ui, locale, activity);
                }
            },
            |ui| self.client_actions(ui, locale, connection, section),
        );
    }

    fn client_actions(
        &mut self,
        ui: &mut Ui,
        locale: Locale,
        connection: &ClientConnection,
        section: Section,
    ) {
        let extra =
            (section == Section::Mcp).then(|| locale.text("Replace token", "Заменить токен"));
        let Some(action) = session_action(ui, locale, extra) else {
            return;
        };
        self.dialog = Some(match action {
            SessionAction::Permissions => Dialog::permissions(connection, section),
            SessionAction::Extra => Dialog::ChangeToken(connection.clone(), TokenAction::Rotate),
            SessionAction::Revoke => {
                Dialog::ChangeToken(connection.clone(), TokenAction::Revoke(section))
            }
        });
    }
}

pub(super) enum SessionAction {
    Permissions,
    Extra,
    Revoke,
}

pub(super) fn session_action(ui: &mut Ui, l: Locale, extra: Option<&str>) -> Option<SessionAction> {
    let mut action = None;
    if ui.button(l.text("Permissions", "Права")).clicked() {
        action = Some(SessionAction::Permissions);
    }
    if let Some(label) = extra
        && ui.button(label).clicked()
    {
        action = Some(SessionAction::Extra);
    }
    if ui.button(l.text("Revoke", "Отозвать")).clicked() {
        action = Some(SessionAction::Revoke);
    }
    action
}

pub(super) fn session_row(
    ui: &mut Ui,
    id: (&str, &str),
    name: &str,
    status: impl FnOnce(&mut Ui),
    actions: impl FnOnce(&mut Ui),
) {
    ui.push_id(id, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong(name);
            status(ui);
        });
        ui.horizontal_wrapped(actions);
        ui.separator();
    });
}

pub(super) fn connection_status(ui: &mut Ui, locale: Locale, online: bool) {
    let (dot, _) = ui.allocate_exact_size(egui::Vec2::splat(8.0), egui::Sense::hover());
    let color = match (online, ui.visuals().dark_mode) {
        (true, true) => egui::Color32::from_rgb(89, 205, 159),
        (true, false) => egui::Color32::from_rgb(12, 118, 83),
        (false, _) => ui.visuals().weak_text_color(),
    };
    ui.painter().circle_filled(dot.center(), 3.5, color);
    ui.label(if online {
        locale.text("Online", "На связи")
    } else {
        locale.text("Offline", "Нет связи")
    });
}

fn home_status(
    ui: &mut Ui,
    locale: Locale,
    activity: &interprocess_communication::integrations::HomeActivity,
) {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    connection_status(ui, locale, activity.connected);
    if let Some(at) = activity.last_connected {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let age = now.saturating_sub(at);
        let caption = locale.text("Connected", "Подключение");
        ui.weak(format!("{caption} · {}", elapsed_label(locale, age)));
        ui.ctx()
            .request_repaint_after(Duration::from_secs(60 - age % 60));
    }
}

fn elapsed_label(locale: Locale, seconds: u64) -> String {
    match seconds {
        0..60 => locale.text("just now", "только что").into(),
        60..3600 => format!("{} {}", seconds / 60, locale.text("min ago", "мин назад")),
        3600..86400 => format!("{} {}", seconds / 3600, locale.text("h ago", "ч назад")),
        _ => format!("{} {}", seconds / 86400, locale.text("d ago", "дн. назад")),
    }
}

fn pairing_hint(ui: &mut Ui, locale: Locale, ready: bool) {
    ui.weak(if ready {
        locale.text(
            "Keep this page open while adding the PC in Home Assistant.",
            "Для подключения оставьте страницу открытой и выберите компьютер в Home Assistant.",
        )
    } else {
        locale.text(
            "Connection is not ready yet.",
            "Подключение пока недоступно.",
        )
    });
}
