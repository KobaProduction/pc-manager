use super::{Locale, Manager, device_card, page_header};
use eframe::egui::{self, Ui};
use interprocess_communication::integrations::{
    IntegrationClient, PhoneEvent, PhoneGrants, PhoneMethod,
};
use std::{net::Ipv4Addr, sync::mpsc};
#[path = "phone_worker.rs"]
mod worker;
use worker::Worker;
#[cfg(test)]
#[path = "phone_tests.rs"]
mod tests;

#[derive(Default, PartialEq, Eq)]
enum Visibility {
    #[default]
    Starting,
    Published,
    Unavailable,
}

#[derive(Default)]
pub(super) struct Panel {
    options: Options,
    draft: Option<Options>,
    method: PhoneMethod,
    retry: Option<u8>,
    visibility: Visibility,
    paused: bool,
    show_qr: bool,
    qr: Option<qrcodegen::QrCode>,
    worker: Option<Worker>,
    event: Option<PhoneEvent>,
}

#[derive(Default)]
struct Options {
    address: Option<Ipv4Addr>,
    grants: PhoneGrants,
    password: String,
}

impl Manager {
    pub(super) fn request_phone_tap(&mut self) {
        if let Some(nfc) = &mut self.nfc {
            nfc.request_phone();
        }
    }

    pub(super) fn phone_tap(&mut self, ctx: &egui::Context) {
        if !self
            .nfc
            .as_mut()
            .is_some_and(crate::nfc::NfcPanel::take_tap)
        {
            return;
        }
        self.page = super::Page::Phone;
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
    }

    pub(super) fn phone_page(&mut self, ui: &mut Ui) {
        let channel = self.session.as_ref().and_then(|s| s.integrations().ok());
        let (Some(integrations), Some(channel)) = (&mut self.integrations, channel) else {
            self.phone.leave();
            let text = self
                .locale
                .text("Service unavailable", "Служба сеансов недоступна");
            ui.label(text);
            return;
        };
        let addresses = integrations.phone_addresses();
        if !self.capture_layout && ui.input(|i| i.viewport().minimized) != Some(true) {
            self.phone.receive();
            self.phone.reconcile(&addresses);
            self.phone.show(ui, self.locale, &addresses, channel);
        }
        integrations.phones(ui, self.locale);
    }
}

impl Panel {
    pub(super) fn leave(&mut self) {
        *self = Self::default();
    }

    fn select(&mut self, method: PhoneMethod) {
        self.worker = None;
        self.event = None;
        self.method = method;
        self.retry = None;
        self.visibility = Visibility::Starting;
        self.paused = false;
        self.show_qr = false;
        self.qr = None;
    }

    fn reconcile(&mut self, addresses: &[Ipv4Addr]) {
        if !self
            .options
            .address
            .is_some_and(|ip| addresses.contains(&ip))
        {
            self.select(PhoneMethod::Nearby);
            self.options.address = addresses.first().copied();
            self.draft = None;
        }
    }

    #[cfg(test)]
    fn idle_nearby(&self) -> bool {
        matches!(self.method, PhoneMethod::Nearby)
            && !self.paused
            && matches!(self.event, None | Some(PhoneEvent::Waiting(_)))
    }

    fn show(&mut self, ui: &mut Ui, l: Locale, addresses: &[Ipv4Addr], channel: IntegrationClient) {
        self.header(ui, l);
        if self.worker.is_none()
            && !self.paused
            && let Some(ip) = self.options.address
        {
            self.start(channel, ip, ui.ctx());
        }
        device_card(ui, |ui| self.content(ui, l));
        self.settings(ui, l, addresses);
    }

    fn password(&self) -> String {
        match &self.method {
            PhoneMethod::Password(value) => value.clone(),
            _ => String::new(),
        }
    }

    fn header(&mut self, ui: &mut Ui, l: Locale) {
        let editing = page_header(ui, l.text("Phone", "Телефон"), |ui| {
            let button = egui::Button::new(l.text("Settings", "Параметры"));
            ui.add_enabled(
                self.options.address.is_some()
                    && !matches!(self.event, Some(PhoneEvent::Approval(..))),
                button,
            )
            .clicked()
        });
        if editing {
            self.draft = Some(Options {
                address: self.options.address,
                grants: self.options.grants,
                password: self.password(),
            });
        }
    }

    fn start(&mut self, channel: IntegrationClient, address: Ipv4Addr, ctx: &egui::Context) {
        let method = match &self.method {
            PhoneMethod::Password(value) => PhoneMethod::Password(value.clone()),
            PhoneMethod::Nearby => PhoneMethod::Nearby,
            PhoneMethod::Code => PhoneMethod::Code,
        };
        let access = Access {
            address,
            grants: self.options.grants,
            pairing: method,
        };
        match Worker::start(channel, access, ctx.clone()) {
            Ok(worker) => self.worker = Some(worker),
            Err(_) => self.update_event(PhoneEvent::Failed),
        }
    }

    fn settings(&mut self, ui: &Ui, l: Locale, addresses: &[Ipv4Addr]) {
        let Some(options) = self.draft.as_mut() else {
            return;
        };
        let dialog = super::dialog(ui.ctx(), "phone-options", 390., |ui| {
            options.edit(ui, l, addresses)
        });
        if dialog.inner
            && let Some(mut updated) = self.draft.take()
        {
            let password = std::mem::take(&mut updated.password);
            self.options = updated;
            self.select(Options::method(password));
            ui.ctx().request_repaint();
        } else if dialog.should_close() {
            self.draft = None;
        }
    }

    fn content(&mut self, ui: &mut Ui, l: Locale) {
        if self.options.address.is_none() {
            ui.label(l.text(
                "No local IPv4 connection",
                "Нет подключения к локальной сети IPv4",
            ));
            return;
        }
        if let Some(PhoneEvent::Approval(name, number)) = &self.event {
            if !Self::confirm(ui, l, name, *number, self.worker.as_mut()) {
                self.select(PhoneMethod::Nearby);
                ui.ctx().request_repaint();
            }
            return;
        }
        self.current(ui, l);
    }

    fn current(&mut self, ui: &mut Ui, l: Locale) {
        match &self.event {
            Some(PhoneEvent::Listening(pin)) => {
                Self::invitation(ui, l, pin, &mut self.show_qr, self.qr.as_ref());
            }
            Some(PhoneEvent::Waiting(name)) => self.waiting(ui, l, name),
            Some(event) => {
                ui.label(Self::message(l, event));
            }
            None => {
                ui.weak(l.text("Connecting…", "Подключаемся…"));
            }
        }
        self.actions(ui, l);
    }

    fn waiting(&self, ui: &mut Ui, l: Locale, name: &str) {
        ui.horizontal_wrapped(|ui| {
            ui.strong(name);
            if self.visibility == Visibility::Published {
                ui.weak(l.text("Visible on the local network", "Виден в локальной сети"));
            }
        });
        if matches!(self.method, PhoneMethod::Password(_)) {
            ui.label(l.text("Connect with your password", "Подключение по паролю"));
        }
    }

    fn actions(&mut self, ui: &mut Ui, l: Locale) {
        if let Some(left) = self.retry {
            ui.label(format!(
                "{} {left}",
                l.text("Attempts left", "Осталось попыток")
            ));
        }
        if self.visibility == Visibility::Unavailable {
            ui.label(l.text(
                "Discovery unavailable. Use a code or QR.",
                "Поиск недоступен. Используйте код или QR.",
            ));
        }
        self.manual_hint(ui, l);
        self.switch_method(ui, l);
    }

    fn manual_hint(&self, ui: &mut Ui, l: Locale) {
        if !matches!(self.method, PhoneMethod::Nearby)
            && let Some(ip) = self.options.address
        {
            ui.weak(format!(
                "{}   {ip}",
                l.text("Manual connection", "Для ручного подключения")
            ));
        }
    }

    fn switch_method(&mut self, ui: &mut Ui, l: Locale) {
        let code = !self.paused && matches!(self.method, PhoneMethod::Nearby);
        let label = if self.paused {
            l.text("Retry", "Повторить")
        } else if code {
            l.text("Show code", "Показать код")
        } else {
            l.text("Back to nearby devices", "К устройствам рядом")
        };
        if ui.button(label).clicked() {
            self.select(if code {
                PhoneMethod::Code
            } else {
                PhoneMethod::Nearby
            });
            ui.ctx().request_repaint();
        }
    }

    fn message(l: Locale, event: &PhoneEvent) -> &'static str {
        match event {
            PhoneEvent::TooManyAttempts => l.text("Too many attempts.", "Попытки исчерпаны."),
            PhoneEvent::Expired => l.text("Pairing timed out.", "Время сопряжения истекло."),
            PhoneEvent::Busy => l.text("Pairing in progress.", "Уже идёт сопряжение."),
            PhoneEvent::Saved => l.text("Phone saved", "Телефон сохранён"),
            PhoneEvent::UpdateRequired => l.text(
                "Update PC Manager on your phone to pair.",
                "Для сопряжения обновите PC Manager на телефоне.",
            ),
            _ => l.text(
                "Connection failed. Check the network and try again.",
                "Ошибка подключения. Проверьте сеть и повторите попытку.",
            ),
        }
    }
    fn invitation(
        ui: &mut Ui,
        l: Locale,
        pin: &str,
        show: &mut bool,
        qr: Option<&qrcodegen::QrCode>,
    ) {
        ui.label(l.text(
            "Select this PC under Nearby devices on Android and enter the code.",
            "Выберите этот ПК в разделе «Устройства рядом» на Android и введите код.",
        ));
        ui.label(
            egui::RichText::new(
                pin.split_at_checked(5)
                    .map_or_else(|| pin.to_owned(), |(a, b)| format!("{a}  {b}")),
            )
            .monospace()
            .size(28.),
        );
        ui.toggle_value(show, l.text("QR code", "QR-код"));
        if *show && let Some(qr) = qr {
            paint_qr(ui, qr);
        }
    }
    fn confirm(
        ui: &mut Ui,
        l: Locale,
        name: &str,
        number: u32,
        worker: Option<&mut Worker>,
    ) -> bool {
        ui.strong(name);
        ui.label(l.text("Compare both numbers", "Сверьте цифры с телефоном"));
        ui.heading(format!("{number:06}"));
        let Some(worker) = worker else { return false };
        ui.horizontal_wrapped(|ui| {
            if worker.approval.is_none() {
                ui.weak(l.text("Waiting for the phone…", "Ждём подтверждения на телефоне…"));
            } else if ui
                .button(l.text("Numbers match", "Цифры совпадают"))
                .clicked()
                && let Some(tx) = worker.approval.take()
            {
                let _ = tx.send(());
            }
            !ui.button(l.text("Decline", "Отклонить")).clicked()
        })
        .inner
    }

    fn receive(&mut self) {
        while let Some(worker) = &self.worker {
            match worker.events.try_recv() {
                Ok(PhoneEvent::DiscoveryFailed) => self.visibility = Visibility::Unavailable,
                Ok(PhoneEvent::Published) => self.visibility = Visibility::Published,
                Ok(PhoneEvent::Retry(left)) => self.retry = Some(left),
                Ok(event) => self.update_event(event),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => self.update_event(PhoneEvent::Failed),
            }
        }
    }

    fn update_event(&mut self, event: PhoneEvent) {
        if matches!(event, PhoneEvent::Expired | PhoneEvent::Saved) {
            let method = match std::mem::take(&mut self.method) {
                password @ PhoneMethod::Password(_) if matches!(event, PhoneEvent::Saved) => {
                    password
                }
                _ => PhoneMethod::Nearby,
            };
            self.select(method);
            return;
        }
        self.prepare_event(&event);
        self.event = Some(event);
    }

    fn prepare_event(&mut self, event: &PhoneEvent) {
        match event {
            PhoneEvent::Listening(code) => {
                self.qr = self.options.address.and_then(|ip| invitation_qr(ip, code));
            }
            PhoneEvent::Approval(..) => {
                self.draft = None;
                self.retry = None;
            }
            PhoneEvent::Waiting(_) => {}
            _ => {
                self.select(PhoneMethod::Nearby);
                self.paused = true;
            }
        }
    }
}

impl Options {
    fn method(password: String) -> PhoneMethod {
        if password.is_empty() {
            PhoneMethod::Nearby
        } else {
            PhoneMethod::Password(password)
        }
    }

    fn password(&mut self, ui: &mut Ui, l: Locale) -> bool {
        ui.label(l.text(
            "Optional pairing password",
            "Пароль для подключения (необязательно)",
        ));
        ui.add(
            egui::TextEdit::singleline(&mut self.password)
                .password(true)
                .char_limit(128)
                .hint_text(l.text("At least 12 characters", "От 12 символов")),
        );
        self.password.is_empty()
            || (self.password.chars().count() >= 12
                && self.password.trim() == self.password
                && !self.password.chars().any(char::is_control))
    }

    fn edit(&mut self, ui: &mut Ui, l: Locale, addresses: &[Ipv4Addr]) -> bool {
        ui.heading(l.text("Connection settings", "Параметры подключения"));
        self.network(ui, l, addresses);
        ui.separator();
        ui.strong(l.text("New device permissions", "Права новых устройств"));
        crate::integrations::phone_permissions(ui, l, &mut self.grants);
        ui.separator();
        let valid = self.password(ui, l);
        ui.horizontal(|ui| {
            if ui.button(l.text("Close", "Закрыть")).clicked() {
                ui.close();
            }
            ui.add_enabled(valid, egui::Button::new(l.text("Apply", "Применить")))
                .clicked()
        })
        .inner
    }

    fn network(&mut self, ui: &mut Ui, l: Locale, addresses: &[Ipv4Addr]) {
        ui.horizontal_wrapped(|ui| {
            ui.label(l.text("Computer address", "Адрес компьютера"));
            egui::ComboBox::from_id_salt("phone-address")
                .selected_text(self.address.map(|ip| ip.to_string()).unwrap_or_default())
                .show_ui(ui, |ui| {
                    for ip in addresses {
                        ui.selectable_value(&mut self.address, Some(*ip), ip.to_string());
                    }
                });
        });
    }
}
struct Access {
    address: Ipv4Addr,
    grants: PhoneGrants,
    pairing: PhoneMethod,
}
fn invitation_qr(ip: Ipv4Addr, pin: &str) -> Option<qrcodegen::QrCode> {
    qrcodegen::QrCode::encode_text(
        &format!("kobapc://pair/{ip}/{pin}"),
        qrcodegen::QrCodeEcc::Medium,
    )
    .ok()
}
fn paint_qr(ui: &mut Ui, qr: &qrcodegen::QrCode) {
    let pixels = ui.ctx().pixels_per_point();
    let size = qr.size();
    let span = f32::from(i16::try_from(size + 8).unwrap_or_default());
    let unit = (ui.available_width().min(204.) * pixels / span)
        .floor()
        .max(1.)
        / pixels;
    let (area, _) = ui.allocate_exact_size(egui::Vec2::splat(span * unit), egui::Sense::hover());
    ui.painter().rect_filled(area, 0., egui::Color32::WHITE);
    paint_modules(ui, qr, area, unit);
}
fn paint_modules(ui: &Ui, qr: &qrcodegen::QrCode, area: egui::Rect, unit: f32) {
    let size = qr.size();
    let offset = |n: i32| f32::from(i16::try_from(n + 4).unwrap_or_default()) * unit;
    for y in 0..size {
        for x in 0..size {
            if qr.get_module(x, y) {
                let pos = area.min + egui::vec2(offset(x), offset(y));
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(pos, egui::Vec2::splat(unit)),
                    0.,
                    egui::Color32::BLACK,
                );
            }
        }
    }
}
