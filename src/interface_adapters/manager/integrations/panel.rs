use super::fields::{PortAction, authentication_label, edit_port, integration_row};
use super::{
    AdminState, Change, Dialog, Integrations, Locale, McpConnection, PermissionEdit, RequestScope,
    Section, TokenAction, Work, authentication, lock_pending, progress_slot,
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

fn permissions_clicked(ui: &mut Ui, locale: Locale) -> bool {
    ui.button(locale.text("Permissions", "Разрешения"))
        .clicked()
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
        let settings = &state.settings;
        pairing_hint(ui, locale, state.home_assistant_ready);
        ui.horizontal_wrapped(|ui| {
            if permissions_clicked(ui, locale) {
                self.dialog = Some(Dialog::Permissions(PermissionEdit {
                    connection: None,
                    values: settings.home_assistant_permissions,
                }));
            }
            let pairing = egui::Button::new(locale.text("Pairing code", "Код подключения"));
            if ui
                .add_enabled(state.home_assistant_ready, pairing)
                .clicked()
            {
                self.dialog = Some(Dialog::Pairing(None));
            }
        });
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

    fn clients(&mut self, ui: &mut Ui, locale: Locale, connections: &[McpConnection]) {
        ui.separator();
        ui.strong(locale.text("Client connections", "Подключения клиентов"));
        for connection in connections {
            self.connection_row(ui, locale, connection);
        }
        if ui
            .button(locale.text("Create connection", "Создать подключение"))
            .clicked()
        {
            self.dialog = Some(Dialog::Create(String::new()));
        }
    }

    fn connection_row(&mut self, ui: &mut Ui, locale: Locale, connection: &McpConnection) {
        ui.add(egui::Label::new(egui::RichText::new(&connection.name).strong()).wrap());
        ui.horizontal_wrapped(|ui| {
            if permissions_clicked(ui, locale) {
                self.dialog = Some(Dialog::permissions(connection));
            }
            for (name, action) in [
                (
                    locale.text("Replace token", "Заменить токен"),
                    TokenAction::Rotate,
                ),
                (locale.text("Revoke", "Отозвать"), TokenAction::Revoke),
            ] {
                if ui.button(name).clicked() {
                    self.dialog = Some(Dialog::ChangeToken(connection.clone(), action));
                }
            }
        });
        ui.separator();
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
