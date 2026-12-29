#[path = "nfc/editor.rs"]
mod editor;
#[cfg(windows)]
#[path = "nfc/pairing.rs"]
mod pairing;
#[path = "nfc/record.rs"]
mod record;
#[cfg(test)]
#[path = "nfc/tests.rs"]
mod tests;

use crate::{
    nfc_worker::{Client, Command, Event, FileOperation},
    presentation::{Locale, device_card, dialog},
};
use domain::nfc::{Draft, Snapshot, Status, WriteRequest};
use editor::{Action, Change, Editor};
use eframe::egui::{self, Context, Ui};
use interprocess_communication::nfc::NfcChannel;
use record::{FormAction, RecordForm};
use std::io;

pub struct NfcPanel {
    client: Client,
    state: Snapshot,
    draft: Option<Draft>,
    form: Option<RecordForm>,
    confirmation: Option<WriteRequest>,
    generation: u64,
    #[cfg(windows)]
    pending_tap: Option<std::time::Instant>,
    #[cfg(windows)]
    pairing: Result<domain::nfc::pairing::Setup, Status>,
    file_busy: bool,
    writing: bool,
    recovery_required: bool,
    status: Option<Status>,
}

impl NfcPanel {
    #[cfg(windows)]
    pub(crate) fn request_phone(&mut self) {
        self.pending_tap = Some(std::time::Instant::now());
    }

    #[cfg(windows)]
    pub(crate) fn take_tap(&mut self) -> Option<String> {
        use std::fmt::Write as _;
        let requested = self.pending_tap?;
        self.receive();
        if self.state.status == Status::Unavailable && requested.elapsed().as_secs() < 10 {
            return None;
        }
        self.pending_tap = None;
        if requested.elapsed().as_secs() >= 10 || self.busy() || self.draft.is_some() {
            return None;
        }
        let mut token = String::from("nfc:");
        for byte in self.state.phone_token()? {
            write!(token, "{byte:02x}").ok()?;
        }
        Some(token)
    }
    pub(crate) fn open_preview(&mut self, edit: bool) -> bool {
        self.receive();
        let Ok(draft) = Draft::from_snapshot(&self.state) else {
            return false;
        };
        if edit {
            self.form = Some(
                draft
                    .records()
                    .first()
                    .map_or_else(RecordForm::default, |record| RecordForm::edit(0, record)),
            );
        }
        self.draft = Some(draft);
        true
    }

    pub fn connect(channel: NfcChannel, context: Context) -> io::Result<Self> {
        let client = Client::connect(channel, move || context.request_repaint())?;
        Ok(Self::new(client))
    }
    fn new(client: Client) -> Self {
        Self {
            client,
            state: Snapshot::default(),
            draft: None,
            form: None,
            confirmation: None,
            generation: 0,
            #[cfg(windows)]
            pending_tap: None,
            #[cfg(windows)]
            pairing: Err(Status::Unavailable),
            file_busy: false,
            writing: false,
            recovery_required: false,
            status: None,
        }
    }

    fn busy(&self) -> bool {
        self.writing || self.file_busy
    }

    pub fn show(&mut self, ui: &mut Ui, locale: Locale) {
        self.receive();
        if !self.state.present && self.draft.is_none() {
            return;
        }
        device_card(ui, |ui| self.card(ui, locale));
        if self.form.is_some() {
            self.show_form(ui.ctx(), locale);
        } else if self.confirmation.is_some() {
            self.confirm_write(ui.ctx(), locale);
        } else if self.draft.is_some() {
            self.editor(ui.ctx(), locale);
        }
    }

    fn card(&mut self, ui: &mut Ui, locale: Locale) {
        let recovery = self.recovery_required && self.draft.is_none();
        let activate = self.header(ui, locale, recovery);
        ui.horizontal_wrapped(|ui| self.summary(ui, locale));
        #[cfg(windows)]
        if !recovery && self.draft.is_none() && self.state.status == Status::Ready {
            self.offer_pairing(ui, locale);
        }
        if activate && recovery {
            self.refresh();
        } else if activate {
            self.begin_edit();
        }
        if self.draft.is_none()
            && let Some(status) = self.status
        {
            ui.label(status_text(locale, status));
        }
    }

    fn header(&self, ui: &mut Ui, locale: Locale, recovery: bool) -> bool {
        let ((), activate) = egui::Sides::new().shrink_left().truncate().show(
            ui,
            |ui| {
                ui.heading("NFC");
                ui.weak(&self.state.name);
            },
            |ui| self.open_button(ui, locale, recovery),
        );
        activate
    }
    fn open_button(&self, ui: &mut Ui, locale: Locale, recovery: bool) -> bool {
        let (title, enabled) = if recovery {
            (
                locale.text("Read tag again", "Прочитать метку заново"),
                !self.writing,
            )
        } else {
            (
                locale.text("Records", "Записи"),
                self.state.status == Status::Ready && !self.busy(),
            )
        };
        ui.add_enabled(enabled, egui::Button::new(title)).clicked()
    }

    fn summary(&self, ui: &mut Ui, locale: Locale) {
        ui.label(if self.state.status == Status::Ready {
            match self.state.field {
                Some(true) => locale.text("NFC device nearby", "Устройство NFC рядом"),
                Some(false) => status_text(locale, Status::Ready),
                None => field_unknown(locale),
            }
        } else {
            status_text(locale, self.state.status)
        });
        if self.state.status == Status::Ready {
            ui.weak(memory(
                locale,
                self.state.content.len(),
                self.state.max_content_size,
            ));
        }
    }

    fn begin_edit(&mut self) {
        match Draft::from_snapshot(&self.state) {
            Ok(draft) => {
                self.generation = self.generation.wrapping_add(1);
                self.draft = Some(draft);
                self.status = None;
            }
            Err(status) => self.status = Some(status),
        }
    }

    fn receive(&mut self) {
        while let Some(event) = self.client.next() {
            self.apply_event(event);
        }
    }

    fn observe(&mut self, state: Snapshot) {
        #[cfg(windows)]
        if self.state.content != state.content
            || self.state.status != state.status
            || self.state.writable != state.writable
            || self.state.max_content_size != state.max_content_size
        {
            self.pairing = pairing::prepare(&state);
        }
        self.state = state;
    }

    fn apply_event(&mut self, event: Event) {
        match event {
            Event::Observed(state) => self.observe(state),
            Event::Disconnected => self.state.status = Status::Unavailable,
            Event::Written(status) => self.written(status),
            Event::Refreshed(state) => self.refreshed(state),
            Event::Imported(generation, result) => self.imported(generation, result),
            Event::Exported(generation, result) => {
                self.file_busy = false;
                if self.generation == generation {
                    self.status = result.err();
                }
            }
        }
    }

    fn written(&mut self, status: Status) {
        self.writing = false;
        self.recovery_required = status == Status::UnknownOutcome;
        if status == Status::Ready {
            self.close();
        } else {
            self.status = Some(status);
        }
    }
    fn refreshed(&mut self, state: Snapshot) {
        self.writing = false;
        match Draft::from_snapshot(&state) {
            Ok(draft) => {
                self.observe(state);
                if self.draft.is_some() {
                    self.generation = self.generation.wrapping_add(1);
                    self.draft = Some(draft);
                }
                self.recovery_required = false;
                self.status = None;
            }
            Err(status) => self.status = Some(status),
        }
    }
    fn imported(&mut self, generation: u64, result: Result<Option<Vec<u8>>, Status>) {
        self.file_busy = false;
        if generation == self.generation
            && let Some(draft) = &mut self.draft
        {
            self.status = result
                .and_then(|bytes| match bytes {
                    Some(bytes) => draft.import(&bytes),
                    None => Ok(()),
                })
                .err();
        }
    }

    fn close(&mut self) {
        self.confirmation = None;
        self.form = None;
        self.draft = None;
        self.status = self.recovery_required.then_some(Status::UnknownOutcome);
    }

    fn editor(&mut self, context: &Context, locale: Locale) {
        let Some(draft) = &self.draft else { return };
        let prepared = draft.prepare(&self.state).ok();
        let modal = Editor::new(self, draft, locale, prepared.is_some()).show(context);
        if modal.should_close() && !self.writing && !draft.dirty() {
            self.close();
            return;
        }
        self.apply_editor_action(modal.inner, prepared);
        if self.form.is_some() || self.confirmation.is_some() {
            context.request_repaint();
        }
    }

    fn apply_editor_action(&mut self, action: Action, prepared: Option<WriteRequest>) {
        match action {
            Action::None => {}
            Action::Close => self.close(),
            Action::PairPhone => self.add_phone(),
            Action::Add => self.form = Some(RecordForm::default()),
            Action::Record(change) => self.edit_record(change),
            Action::Import => self.file_task(FileOperation::Import(self.generation)),
            Action::Export => self.export(),
            Action::Confirm => self.confirmation = prepared,
            Action::Refresh => self.refresh(),
        }
    }

    fn add_phone(&mut self) {
        let mut nonce = [0u8; 32];
        if let Some(draft) = &mut self.draft {
            self.status = getrandom::fill(&mut nonce)
                .map_err(|_| Status::Failed)
                .and_then(|()| draft.enable_phone(&nonce))
                .err();
        }
    }

    fn edit_record(&mut self, change: Change) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        match change {
            Change::Edit(index) => {
                self.form = draft
                    .records()
                    .get(index)
                    .map(|record| RecordForm::edit(index, record));
            }
            Change::Remove(index) => self.status = draft.remove(index).err(),
            Change::Move(from, to) => self.status = draft.move_record(from, to).err(),
            Change::Duplicate(index) => self.status = draft.duplicate(index).err(),
        }
    }
    fn export(&mut self) {
        let Some(draft) = &self.draft else {
            return;
        };
        match draft.bytes() {
            Ok(bytes) => self.file_task(FileOperation::Export(self.generation, bytes)),
            Err(status) => self.status = Some(status),
        }
    }

    fn show_form(&mut self, context: &Context, locale: Locale) {
        let Some(form) = &mut self.form else { return };
        let response = dialog(context, "nfc-record-form", 400.0, |ui| {
            form.show(ui, locale)
        });
        if response.inner == FormAction::Save {
            if let Some(draft) = &mut self.draft
                && form.save(draft)
            {
                self.form = None;
            }
        } else if response.inner == FormAction::Cancel || (response.should_close() && !form.dirty())
        {
            self.form = None;
        }
    }

    fn confirm_write(&mut self, context: &Context, locale: Locale) {
        let response = dialog(context, "nfc-write-confirmation", 400.0, |ui| {
            write_dialog(ui, locale)
        });
        if response.inner == FormAction::Save {
            if let Some(request) = self.confirmation.take() {
                self.submit(request);
            }
        } else if response.should_close() || response.inner == FormAction::Cancel {
            self.confirmation = None;
        }
    }

    fn submit(&mut self, request: WriteRequest) {
        if let Err(status) = request.validate(&self.state) {
            self.status = Some(status);
            return;
        }
        if self.recovery_required {
            self.status = Some(Status::UnknownOutcome);
            return;
        }
        self.writing = self.client.send(Command::Write(request));
        if !self.writing {
            self.status = Some(Status::Unavailable);
        }
    }

    fn refresh(&mut self) {
        self.writing = self.client.send(Command::Refresh);
        if !self.writing {
            self.status = Some(Status::Unavailable);
        }
    }

    fn file_task(&mut self, operation: FileOperation) {
        self.file_busy = self.client.file_task(operation).is_ok();
        if !self.file_busy {
            self.status = Some(Status::Failed);
        }
    }
}

fn write_dialog(ui: &mut Ui, locale: Locale) -> FormAction {
    ui.heading(locale.text("Write NFC tag?", "Записать метку NFC?"));
    ui.label(locale.text(
        "The draft will replace the records stored on the tag.",
        "Черновик заменит записи на метке.",
    ));
    ui.horizontal(|ui| {
        if ui.button(locale.text("Cancel", "Отмена")).clicked() {
            return FormAction::Cancel;
        }
        if ui.button(locale.text("Write", "Записать")).clicked() {
            return FormAction::Save;
        }
        FormAction::None
    })
    .inner
}

fn memory(locale: Locale, used: usize, limit: usize) -> String {
    format!("{used} / {limit} {}", locale.text("bytes", "байт"))
}

fn field_unknown(locale: Locale) -> &'static str {
    locale.text(
        "NFC field status unavailable",
        "Не удалось определить состояние поля NFC",
    )
}

fn status_text(locale: Locale, value: Status) -> &'static str {
    match value {
        Status::Ready => locale.text("Ready", "Готово"),
        Status::Absent | Status::Unavailable => locale.text("Tag unavailable", "Метка недоступна"),
        Status::Denied => locale.text("Access denied", "Доступ запрещён"),
        Status::Failed => locale.text("Operation failed", "Ошибка операции"),
        Status::TimedOut => locale.text("Timed out", "Истекло время ожидания"),
        Status::Busy => locale.text("NFC controller busy", "Контроллер NFC занят"),
        Status::ReadOnly => locale.text("Read-only tag", "Метка только для чтения"),
        Status::Incompatible => {
            locale.text("Incompatible module driver", "Несовместимый драйвер модуля")
        }
        Status::DriverMissing => locale.text("NFC driver missing", "Драйвер NFC отсутствует"),
        other => record_status(locale, other),
    }
}
fn record_status(locale: Locale, value: Status) -> &'static str {
    match value {
        Status::Conflict => locale.text(
            "Tag contents changed. Reopen the editor before writing.",
            "Содержимое метки изменилось. Откройте редактор заново.",
        ),
        Status::InvalidData => locale.text(
            "Invalid record or message size",
            "Некорректная запись или размер сообщения",
        ),
        Status::UnknownOutcome => locale.text(
            "Write outcome could not be verified",
            "Результат записи не подтверждён",
        ),
        _ => locale.text("Operation failed", "Ошибка операции"),
    }
}
