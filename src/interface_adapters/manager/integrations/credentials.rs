use super::{
    AdminState, DialogAction, DialogControls, Locale, Section, admin_error, close, footer,
};
use eframe::egui::{self, Ui};

pub(super) fn pairing_dialog(
    ui: &mut Ui,
    code: Option<&str>,
    available: bool,
    controls: DialogControls<'_>,
) -> DialogAction {
    let locale = controls.locale;
    ui.heading(locale.text("Pairing code", "Код подключения"));
    ui.label(locale.text(
        "Paste the code in Home Assistant within five minutes. Keep this page open.",
        "Вставьте код в Home Assistant в течение пяти минут. Оставьте эту страницу открытой.",
    ));
    if let Some(code) = code {
        copy_row(ui, locale, code);
    }
    if !available && controls.error.is_none() {
        ui.weak(admin_error(locale, "pairing-closed"));
    }
    controls.actions(
        ui,
        pairing_caption(locale, code),
        available,
        DialogAction::GeneratePairing,
    )
}

fn pairing_caption(locale: Locale, code: Option<&str>) -> &'static str {
    if code.is_some() {
        locale.text("Replace pairing code", "Создать новый код")
    } else {
        locale.text("Generate pairing code", "Создать код подключения")
    }
}

pub(super) fn addresses(
    ui: &mut Ui,
    locale: Locale,
    state: Option<&AdminState>,
    section: Section,
) -> DialogAction {
    ui.heading(locale.text("Connection addresses", "Адреса подключения"));
    let Some(state) = state else {
        ui.label(locale.text("Session unavailable", "Сеанс недоступен"));
        return footer(ui, |_| {}, |ui| close(ui, locale));
    };
    let ready = match section {
        Section::HomeAssistant => state.home_assistant_ready,
        Section::Mcp => state.mcp_ready,
    };
    if !ready {
        ui.weak(admin_error(locale, "pairing-closed"));
    }
    display_rows(ui, locale, &connection_addresses(state, section));
    footer(
        ui,
        |ui| copy_authority(ui, locale, state, section),
        |ui| close(ui, locale),
    )
}

fn connection_addresses(state: &AdminState, section: Section) -> Vec<String> {
    let settings = &state.settings;
    let (scheme, port, path) = match section {
        Section::HomeAssistant => ("wss", settings.home_assistant_port, "pc-manager/v1"),
        Section::Mcp if settings.mcp_lan => ("https", settings.mcp_port, "mcp"),
        Section::Mcp => return vec![format!("http://localhost:{}/mcp", settings.mcp_port)],
    };
    state
        .addresses
        .iter()
        .map(|host| format!("{scheme}://{}:{port}/{path}", url_host(host)))
        .collect()
}
fn display_rows(ui: &mut Ui, locale: Locale, rows: &[String]) {
    if rows.is_empty() {
        ui.weak(locale.text("No connection addresses", "Нет адресов подключения"));
    } else {
        egui::ScrollArea::vertical()
            .max_height(ui.ctx().content_rect().height() * 0.42)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for row in rows {
                    copy_row(ui, locale, row);
                }
            });
    }
}
fn copy_authority(ui: &mut Ui, locale: Locale, state: &AdminState, section: Section) {
    if section == Section::Mcp
        && let Some(authority) = &state.mcp_authority
        && ui
            .add(
                egui::Button::new(
                    locale.text("Copy trust certificate", "Копировать сертификат доверия"),
                )
                .wrap(),
            )
            .clicked()
    {
        ui.ctx().copy_text(authority.clone());
    }
}
fn url_host(host: &str) -> std::borrow::Cow<'_, str> {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]").into()
    } else {
        host.into()
    }
}

fn copy_row(ui: &mut Ui, locale: Locale, value: &str) {
    egui::Frame::group(ui.style())
        .inner_margin(10.0)
        .show(ui, |ui| {
            egui::Sides::new().shrink_left().wrap().show(
                ui,
                |ui| selectable_code(ui, value),
                |ui| {
                    if ui.button(locale.text("Copy", "Копировать")).clicked() {
                        ui.ctx().copy_text(value.to_owned());
                    }
                },
            );
        });
}

fn selectable_code(ui: &mut Ui, value: &str) -> egui::Response {
    ui.add(
        egui::Label::new(egui::RichText::new(value).monospace())
            .wrap()
            .selectable(true),
    )
}
pub(super) fn copy_credential(ui: &mut Ui, locale: Locale, credential: &str) -> DialogAction {
    ui.heading(locale.text("Connection key", "Ключ подключения"));
    copy_row(ui, locale, credential);
    footer(ui, |_| {}, |ui| close(ui, locale))
}
