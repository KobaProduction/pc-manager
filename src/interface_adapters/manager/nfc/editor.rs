use super::{Locale, NfcPanel, dialog, field_unknown, memory, record::Summary, status_text};
use crate::icons::icon;
use domain::nfc::{Draft, Status, ndef::Record};
use eframe::egui::{self, Ui};

#[derive(Clone, Copy)]
pub(super) enum Action {
    None,
    Add,
    PairPhone,
    Record(Change),
    Import,
    Export,
    Confirm,
    Refresh,
    Close,
}
#[derive(Clone, Copy)]
pub(super) enum Change {
    Edit(usize),
    Remove(usize),
    Move(usize, usize),
    Duplicate(usize),
}

pub(super) struct Editor<'a> {
    panel: &'a NfcPanel,
    draft: &'a Draft,
    locale: Locale,
    size: usize,
    editable: bool,
    can_write: bool,
}

impl<'a> Editor<'a> {
    pub(super) fn new(
        panel: &'a NfcPanel,
        draft: &'a Draft,
        locale: Locale,
        prepared: bool,
    ) -> Self {
        let size = draft.bytes().map_or(0, |bytes| bytes.len());
        let editable = panel.state.status == Status::Ready
            && panel.state.writable
            && !draft.conflicts(&panel.state)
            && !panel.recovery_required
            && !panel.busy();
        let can_write = editable && prepared && panel.state.field == Some(false);
        Self {
            panel,
            draft,
            locale,
            size,
            editable,
            can_write,
        }
    }

    pub(super) fn show(&self, context: &egui::Context) -> egui::ModalResponse<Action> {
        dialog(context, "nfc-records", 510.0, |ui| {
            self.heading(ui);
            let mut action = self.records(ui);
            let add = egui::Button::new(self.locale.text("Add record", "Добавить запись"));
            if ui.add_enabled(self.editable, add).clicked() {
                action = Action::Add;
            }
            self.add_pairing(ui, &mut action);
            self.feedback(ui);
            if self.reload(ui) {
                action = Action::Refresh;
            }
            self.footer(ui, &mut action);
            action
        })
    }
    fn add_pairing(&self, ui: &mut Ui, action: &mut Action) {
        if self
            .draft
            .records()
            .first()
            .is_none_or(|r| r.phone_token().is_none())
        {
            let add = egui::Button::new(
                self.locale
                    .text("Launch PC Manager via NFC", "Запуск PC Manager по NFC"),
            );
            if ui.add_enabled(self.editable, add).clicked() {
                *action = Action::PairPhone;
            }
            ui.weak(self.locale.text(
                "Moves pairing to the first record. Existing records stay on the tag.",
                "Запись подключения станет первой. Остальные записи останутся на метке.",
            ));
        }
    }
    fn heading(&self, ui: &mut Ui) {
        let locale = self.locale;
        ui.spacing_mut().item_spacing.y = 5.0;
        egui::Sides::new().show(
            ui,
            |ui| ui.heading(locale.text("Records", "Записи")),
            |ui| {
                ui.weak(memory(locale, self.size, self.panel.state.max_content_size));
            },
        );
    }

    fn records(&self, ui: &mut Ui) -> Action {
        let records = self.draft.records();
        if records.is_empty() {
            ui.weak(self.locale.text("No records", "Записей пока нет"));
            return Action::None;
        }
        let mut action = Action::None;
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() * 0.43).min(310.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (index, record) in records.iter().enumerate() {
                    if let Some(change) = self.row(ui, record, index) {
                        action = Action::Record(change);
                    }
                }
            });
        action
    }

    fn feedback(&self, ui: &mut Ui) {
        let locale = self.locale;
        let state = &self.panel.state;
        let conflict = self.draft.conflicts(state);
        if self.size > state.max_content_size {
            ui.label(locale.text("Not enough space on the tag", "На метке недостаточно места"));
            return;
        }
        if let Some(status) = self.panel.status.or(conflict.then_some(Status::Conflict)) {
            ui.label(status_text(locale, status));
        } else if state.status != Status::Ready {
            ui.label(status_text(locale, state.status));
        } else if self.draft.dirty() {
            field_hint(ui, locale, state.field);
        }
    }
    fn reload(&self, ui: &mut Ui) -> bool {
        let label = self
            .locale
            .text("Reload records from tag", "Загрузить записи с метки заново");
        self.panel.recovery_required
            && ui
                .add_enabled(!self.panel.busy(), egui::Button::new(label))
                .clicked()
    }

    fn footer(&self, ui: &mut Ui, action: &mut Action) {
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!self.panel.busy(), |ui| self.files(ui, action));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.actions(ui, action);
            });
        });
    }
    fn files(&self, ui: &mut Ui, action: &mut Action) {
        let locale = self.locale;
        let button = egui::Button::new(locale.text("Import", "Импорт"));
        if ui.add_enabled(self.editable, button).clicked() {
            *action = Action::Import;
        }
        if ui.button(locale.text("Export", "Экспорт")).clicked() {
            *action = Action::Export;
        }
    }
    fn actions(&self, ui: &mut Ui, action: &mut Action) {
        let locale = self.locale;
        let close = if self.draft.dirty() {
            locale.text("Cancel", "Отмена")
        } else {
            locale.text("Close", "Закрыть")
        };
        let button = egui::Button::new(close);
        if ui.add_enabled(!self.panel.writing, button).clicked() {
            *action = Action::Close;
        }
        let write = egui::Button::new(locale.text("Write", "Записать"));
        if self.draft.dirty() && ui.add_enabled(self.can_write, write).clicked() {
            *action = Action::Confirm;
        }
        if self.panel.writing {
            ui.spinner();
        }
    }

    fn row(&self, ui: &mut Ui, record: &Record, index: usize) -> Option<Change> {
        let summary = Summary::new(record, self.locale);
        egui::Frame::group(ui.style())
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let action = self.row_header(ui, &summary, index);
                if !summary.value.is_empty() {
                    ui.add(egui::Label::new(summary.value).wrap().selectable(true));
                }
                action
            })
            .inner
    }

    fn row_header(&self, ui: &mut Ui, summary: &Summary, index: usize) -> Option<Change> {
        if !self.editable {
            ui.strong(summary.title);
            return None;
        }
        let total = self.draft.records().len();
        egui::Sides::new()
            .shrink_left()
            .wrap()
            .show(
                ui,
                |ui| ui.add(egui::Label::new(egui::RichText::new(summary.title).strong()).wrap()),
                |ui| record_actions(ui, self.locale, summary.edit, index, total),
            )
            .1
    }
}

fn record_actions(
    ui: &mut Ui,
    locale: Locale,
    edit: &str,
    index: usize,
    total: usize,
) -> Option<Change> {
    ui.spacing_mut().item_spacing.x = 4.0;
    let mut action = None;
    if tool(ui, "trash", locale.text("Remove", "Удалить")) {
        action = Some(Change::Remove(index));
    }
    if tool(ui, "copy", locale.text("Duplicate", "Дублировать")) {
        action = Some(Change::Duplicate(index));
    }
    action = move_buttons(ui, locale, index, total).or(action);
    if ui.button(edit).clicked() {
        action = Some(Change::Edit(index));
    }
    action
}

fn field_hint(ui: &mut Ui, locale: Locale, field: Option<bool>) {
    match field {
        Some(true) => {
            ui.label(locale.text(
                "Move the phone away to write",
                "Чтобы записать метку, уберите телефон",
            ));
        }
        None => {
            ui.label(field_unknown(locale));
        }
        Some(false) => {}
    }
}
fn move_buttons(ui: &mut Ui, locale: Locale, index: usize, total: usize) -> Option<Change> {
    let mut action = None;
    if index + 1 < total && tool(ui, "down", locale.text("Move down", "Переместить ниже"))
    {
        action = Some(Change::Move(index, index + 1));
    }
    if index > 0 && tool(ui, "up", locale.text("Move up", "Переместить выше")) {
        action = Some(Change::Move(index, index - 1));
    }
    action
}

fn tool(ui: &mut Ui, glyph: &str, label: &str) -> bool {
    let size = egui::Vec2::splat(ui.spacing().interact_size.y - 4.0);
    let button = ui
        .add(egui::Button::new(icon(glyph)).min_size(size))
        .on_hover_text(label);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    button.clicked()
}
