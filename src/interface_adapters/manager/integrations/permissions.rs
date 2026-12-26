use super::{DialogAction, DialogControls, Locale, error_label};
use crate::integrations::{PermissionEdit, Section, TokenAction, authentication};
use domain::integrations::{Change, ClientConnection, DevicePermission};
use eframe::egui::{self, Ui};

pub(super) fn permissions(
    ui: &mut Ui,
    locale: Locale,
    edit: &mut PermissionEdit,
    controls: DialogControls<'_>,
) -> DialogAction {
    ui.heading(match (edit.section, edit.connection.is_some()) {
        (Section::HomeAssistant, true) => {
            locale.text("Connection settings", "Настройки подключения")
        }
        (Section::HomeAssistant, false) => locale.text("Default permissions", "Права по умолчанию"),
        _ => locale.text("Client settings", "Настройки клиента"),
    });
    let reserved = if controls.error.is_some() {
        190.0
    } else {
        150.0
    };
    egui::ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() - reserved).max(64.0))
        .auto_shrink([false, true])
        .show(ui, |ui| permission_fields(ui, locale, edit));
    let (change, valid) = permission_change(edit);
    controls.confirm(ui, locale.text("Save", "Сохранить"), change, valid)
}

fn permission_change(edit: &mut PermissionEdit) -> (Change, bool) {
    match &mut edit.connection {
        Some(connection) => {
            connection.permissions = edit.values;
            (
                match edit.section {
                    Section::HomeAssistant => {
                        Change::EditHomeAssistantConnection(connection.clone())
                    }
                    Section::Mcp => Change::EditMcpConnection(connection.clone()),
                },
                valid_connection_name(&connection.name),
            )
        }
        None => (Change::HomeAssistantPermissions(edit.values), true),
    }
}

type PermissionLabel = (DevicePermission, &'static str, &'static str);
const SHARED: &[PermissionLabel] = &[
    (
        DevicePermission::Brightness,
        "Change brightness",
        "Изменять яркость",
    ),
    (
        DevicePermission::Volume,
        "Change volume and mute",
        "Управлять громкостью и звуком",
    ),
    (
        DevicePermission::Playback,
        "Control playback",
        "Управлять воспроизведением",
    ),
    (
        DevicePermission::Performance,
        "Change performance mode",
        "Менять режим производительности",
    ),
    (
        DevicePermission::PowerScheme,
        "Change Windows power plan",
        "Менять схему питания Windows",
    ),
];
const HOME_ASSISTANT: &[PermissionLabel] = &[
    (
        DevicePermission::ChargeLimit,
        "Change charge limit",
        "Менять порог заряда",
    ),
    (
        DevicePermission::EnergySaver,
        "Change energy saver",
        "Управлять энергосбережением",
    ),
];
fn permission_fields(ui: &mut Ui, locale: Locale, edit: &mut PermissionEdit) {
    ui.spacing_mut().item_spacing.y = 5.0;
    client_identity(ui, locale, edit);
    device_permissions(ui, locale, edit);
    session_permissions(ui, locale, edit);
}
fn client_identity(ui: &mut Ui, locale: Locale, edit: &mut PermissionEdit) {
    if let Some(connection) = &mut edit.connection {
        connection_name(ui, locale, &mut connection.name);
        if !valid_connection_name(&connection.name) {
            error_label(ui, invalid_connection_name(locale));
        }
    } else {
        ui.weak(locale.text(
            "Only applies to future pairings.",
            "Только для будущих подключений.",
        ));
    }
    if edit.section == Section::Mcp {
        ui.checkbox(
            &mut edit.values.read,
            locale.text("Read device state", "Читать состояние устройства"),
        );
    }
}
fn device_permissions(ui: &mut Ui, locale: Locale, edit: &mut PermissionEdit) {
    let extra = if edit.section == Section::HomeAssistant {
        HOME_ASSISTANT
    } else {
        &[]
    };
    for &(permission, en, ru) in SHARED.iter().chain(extra) {
        let mut on = edit.values.device(permission);
        if ui.checkbox(&mut on, locale.text(en, ru)).changed() {
            edit.values.set_device(permission, on);
        }
    }
}
fn session_permissions(ui: &mut Ui, locale: Locale, edit: &mut PermissionEdit) {
    ui.checkbox(
        &mut edit.values.lock,
        locale.text("Lock the PC", "Блокировать компьютер"),
    );
    ui.checkbox(
        &mut edit.values.shutdown,
        locale.text("Allow orderly shutdown", "Разрешить выключение компьютера"),
    );
}

pub(super) fn create_connection(
    ui: &mut Ui,
    locale: Locale,
    name: &mut String,
    controls: DialogControls<'_>,
) -> DialogAction {
    ui.heading(locale.text("Create connection", "Создать подключение"));
    connection_name(ui, locale, name);
    let valid = valid_connection_name(name);
    if !name.is_empty() && !valid {
        error_label(ui, invalid_connection_name(locale));
    }
    controls.confirm(
        ui,
        locale.text("Create", "Создать"),
        Change::CreateMcpConnection(name.trim().to_owned()),
        valid,
    )
}

fn connection_name(ui: &mut Ui, locale: Locale, name: &mut String) {
    ui.horizontal(|ui| {
        let label = ui.label(locale.text("Name", "Название"));
        ui.add(
            egui::TextEdit::singleline(name)
                .align(egui::Align2::LEFT_CENTER)
                .desired_width(ui.available_width())
                .char_limit(256),
        )
        .labelled_by(label.id);
    });
}

fn valid_connection_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 256 && !name.chars().any(char::is_control)
}

fn invalid_connection_name(locale: Locale) -> &'static str {
    locale.text(
        "Enter a name of up to 256 bytes without control characters.",
        "Введите непустое название до 256 байт без управляющих символов.",
    )
}

pub(super) fn confirm_authentication(
    ui: &mut Ui,
    locale: Locale,
    mode: bool,
    controls: DialogControls<'_>,
) -> DialogAction {
    ui.heading(locale.text("Change authentication?", "Изменить аутентификацию?"));
    ui.label(authentication(locale, mode));
    controls.confirm(
        ui,
        locale.text("Confirm", "Подтвердить"),
        Change::McpAnonymous(mode),
        true,
    )
}

pub(super) fn change_token(
    ui: &mut Ui,
    locale: Locale,
    connection: &ClientConnection,
    action: TokenAction,
    controls: DialogControls<'_>,
) -> DialogAction {
    let (heading, button, change) = token_change(locale, connection, action);
    ui.heading(heading);
    ui.label(&connection.name);
    ui.label(match action {
        TokenAction::Revoke(Section::HomeAssistant) => locale.text(
            "Other connections will keep their access.",
            "Остальные подключения продолжат работать.",
        ),
        _ => locale.text(
            "The current token will stop working.",
            "Текущий токен перестанет работать.",
        ),
    });
    controls.confirm(ui, button, change, true)
}
fn token_change(
    locale: Locale,
    connection: &ClientConnection,
    action: TokenAction,
) -> (&'static str, &'static str, Change) {
    match action {
        TokenAction::Rotate => (
            locale.text("Replace the token?", "Заменить токен?"),
            locale.text("Replace token", "Заменить токен"),
            Change::RotateMcpConnection(connection.id.clone()),
        ),
        TokenAction::Revoke(Section::HomeAssistant) => (
            locale.text("Revoke this connection?", "Отозвать подключение?"),
            locale.text("Revoke", "Отозвать"),
            Change::DeleteHomeAssistantConnection(connection.id.clone()),
        ),
        TokenAction::Revoke(Section::Mcp) => (
            locale.text("Revoke this connection?", "Отозвать подключение?"),
            locale.text("Revoke", "Отозвать"),
            Change::DeleteMcpConnection(connection.id.clone()),
        ),
    }
}
