use super::{Locale, status_text};
use domain::nfc::{
    Draft, Status,
    ndef::{Record, Value},
};
use eframe::egui::{self, Ui};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Template {
    #[default]
    Text,
    Link,
    Phone,
    Email,
}

#[derive(Default)]
pub(super) struct RecordForm {
    index: Option<usize>,
    replace: bool,
    template: Template,
    content: String,
    original: (Template, String),
    error: Option<Status>,
}

#[derive(PartialEq, Eq)]
pub(super) enum FormAction {
    None,
    Save,
    Cancel,
}

impl Template {
    fn parse(uri: String) -> (Self, String) {
        if let Some(number) = uri.strip_prefix("tel:") {
            return (Self::Phone, number.to_owned());
        }
        if let Some(address) = uri.strip_prefix("mailto:") {
            return (Self::Email, address.to_owned());
        }
        (Self::Link, uri)
    }
    fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::Text => locale.text("Text", "Текст"),
            Self::Link => locale.text("Link", "Ссылка"),
            Self::Phone => locale.text("Phone", "Телефон"),
            Self::Email => locale.text("Email", "Почта"),
        }
    }
}

pub(super) struct Summary {
    pub(super) title: &'static str,
    pub(super) value: String,
    pub(super) edit: &'static str,
}

impl Summary {
    pub(super) fn new(record: &Record, locale: Locale) -> Self {
        let (template, value) = match record.value() {
            Value::Text(value) => (Template::Text, value),
            Value::Uri(uri) => Template::parse(uri),
            Value::Opaque => return Self::opaque(record, locale),
        };
        Self {
            title: template.label(locale),
            value,
            edit: locale.text("Edit", "Изменить"),
        }
    }
    fn opaque_content(record: &Record, locale: Locale) -> (&'static str, String) {
        if record.phone_token().is_some() {
            (
                "Koba PC Manager",
                locale
                    .text("Android pairing", "Подключение Android")
                    .to_owned(),
            )
        } else if record.kind == b"com.xiaomi.mi_connect_service:externaltype" {
            (
                locale.text("Xiaomi connection record", "Запись подключения Xiaomi"),
                String::new(),
            )
        } else {
            (
                locale.text("NDEF record", "Запись NDEF"),
                String::from_utf8_lossy(&record.kind).into_owned(),
            )
        }
    }
    fn opaque(record: &Record, locale: Locale) -> Self {
        let (title, value) = Self::opaque_content(record, locale);
        Self {
            title,
            value,
            edit: locale.text("Replace", "Заменить"),
        }
    }
}

impl RecordForm {
    #[cfg(test)]
    pub(super) fn with_text(content: &str) -> Self {
        Self {
            content: content.into(),
            ..Self::default()
        }
    }

    pub(super) fn edit(index: usize, record: &Record) -> Self {
        let value = record.value();
        let replace = matches!(value, Value::Opaque);
        let (template, content) = match value {
            Value::Text(text) => (Template::Text, text),
            Value::Uri(uri) => Template::parse(uri),
            Value::Opaque => (Template::Text, String::new()),
        };
        Self {
            index: Some(index),
            replace,
            template,
            original: (template, content.clone()),
            content,
            error: None,
        }
    }

    pub(super) fn dirty(&self) -> bool {
        self.template != self.original.0 || self.content != self.original.1
    }

    fn record(&self) -> Result<Record, Status> {
        match self.template {
            Template::Text => Record::text(&self.content, "en"),
            Template::Link => Record::uri(self.content.trim()),
            Template::Phone if !self.content.trim().is_empty() => {
                Record::uri(&format!("tel:{}", self.content.trim()))
            }
            Template::Email if !self.content.trim().is_empty() => {
                Record::uri(&format!("mailto:{}", self.content.trim()))
            }
            _ => Err(Status::InvalidData),
        }
    }

    pub(super) fn save(&mut self, draft: &mut Draft) -> bool {
        let result = self.record().and_then(|record| match self.index {
            Some(index) => draft.replace(index, record),
            None => draft.add(record),
        });
        self.error = result.err();
        self.error.is_none()
    }

    pub(super) fn show(&mut self, ui: &mut Ui, locale: Locale) -> FormAction {
        ui.spacing_mut().item_spacing.y = 6.0;
        self.header(ui, locale);
        self.input(ui, locale);
        if let Some(status) = self.error {
            ui.label(status_text(locale, status));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let save = ui.button(locale.text("Save", "Сохранить"));
            let cancel = ui.button(locale.text("Cancel", "Отмена"));
            if save.clicked() {
                FormAction::Save
            } else if cancel.clicked() {
                FormAction::Cancel
            } else {
                FormAction::None
            }
        })
        .inner
    }

    fn header(&mut self, ui: &mut Ui, locale: Locale) {
        let heading = if self.replace {
            locale.text("Replace record", "Заменить запись")
        } else if self.index.is_some() {
            locale.text("Edit record", "Изменить запись")
        } else {
            locale.text("Add record", "Добавить запись")
        };
        egui::Sides::new().shrink_left().wrap().show(
            ui,
            |ui| ui.add(egui::Label::new(egui::RichText::new(heading).heading()).wrap()),
            |ui| self.picker(ui, locale),
        );
    }
    fn picker(&mut self, ui: &mut Ui, locale: Locale) {
        egui::ComboBox::from_id_salt("nfc-template")
            .width(108.0)
            .selected_text(self.template.label(locale))
            .show_ui(ui, |ui| {
                for kind in [
                    Template::Text,
                    Template::Link,
                    Template::Phone,
                    Template::Email,
                ] {
                    ui.selectable_value(&mut self.template, kind, kind.label(locale));
                }
            });
    }

    fn input(&mut self, ui: &mut Ui, locale: Locale) {
        let hint = locale.text("Content", "Содержимое");
        if self.template == Template::Text {
            egui::ScrollArea::vertical()
                .max_height(ui.ctx().content_rect().height() * 0.30)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let text = egui::TextEdit::multiline(&mut self.content).desired_rows(2);
                    content(ui, text, hint);
                });
        } else {
            content(ui, egui::TextEdit::singleline(&mut self.content), hint);
        }
    }
}
fn content(ui: &mut Ui, text: egui::TextEdit<'_>, hint: &str) {
    ui.add(
        text.hint_text(hint)
            .desired_width(ui.available_width())
            .char_limit(2048),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editing_phone_and_mail_preserves_the_uri_scheme() {
        for uri in ["tel:+123", "mailto:test@example.org", "https://example.org"] {
            let original = Record::uri(uri).unwrap();
            let form = RecordForm::edit(0, &original);
            assert!(!form.dirty());
            assert_eq!(form.record().unwrap(), original);
        }
    }
}
