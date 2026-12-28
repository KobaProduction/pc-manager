use super::{Locale, Manager, device_card, page_header};
use eframe::egui::{self, Ui};
use interprocess_communication::integrations::{IntegrationClient, PhoneEvent, PhoneGrants};
use std::{io, net::Ipv4Addr, sync::mpsc, thread};
use tokio::sync::oneshot;

#[derive(Default)]
pub(super) struct Panel {
    address: Option<Ipv4Addr>,
    grants: PhoneGrants,
    mode: Method,
    tag: Option<String>,
    password: String,
    retry: Option<u8>,
    direct_only: bool,
    qr: Option<qrcodegen::QrCode>,
    worker: Option<Worker>,
    event: Option<PhoneEvent>,
}

#[derive(Default, PartialEq, Eq)]
enum Method {
    #[default]
    Code,
    Password,
    Nfc,
}

struct Worker {
    _stop: oneshot::Sender<()>,
    approval: Option<oneshot::Sender<()>>,
    events: mpsc::Receiver<PhoneEvent>,
}

impl Manager {
    pub(super) fn request_phone_tap(&mut self) {
        if let Some(nfc) = &mut self.nfc {
            nfc.request_phone();
        }
    }

    pub(super) fn phone_tap(&mut self, ctx: &egui::Context) {
        let Some(token) = self.nfc.as_mut().and_then(crate::nfc::NfcPanel::take_tap) else {
            return;
        };
        if self.phone.worker.is_none() {
            self.phone.tag = Some(token);
            self.phone.mode = Method::Nfc;
            self.page = super::Page::Phone;
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
    }

    pub(super) fn phone_page(&mut self, ui: &mut Ui) {
        let Some(channel) = self
            .session
            .as_ref()
            .and_then(|session| session.integrations().ok())
        else {
            self.phone.stop();
            return;
        };
        let Some(integrations) = &mut self.integrations else {
            return;
        };
        let addresses = integrations.phone_addresses();
        self.phone.show(ui, self.locale, &addresses, channel);
    }
}

impl Panel {
    pub(super) fn leave(&mut self) {
        if self.mode != Method::Password {
            self.stop();
        }
    }
    pub(super) fn stop(&mut self) {
        self.grants.power = false;
        self.worker = None;
        self.event = None;
        self.qr = None;
        self.password.clear();
        self.tag = None;
        if self.mode == Method::Nfc {
            self.mode = Method::Code;
        }
        self.retry = None;
        self.direct_only = false;
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        locale: Locale,
        addresses: &[Ipv4Addr],
        channel: IntegrationClient,
    ) {
        self.receive();
        page_header(ui, locale.text("Phone", "Телефон"), |_| {});
        ui.add_space(12.);
        device_card(ui, |ui| {
            ui.strong(locale.text("Remote control", "Удалённое управление"));
            ui.label(locale.text(
                "Open Koba PC Manager on Android on the same local network.",
                "Откройте Koba PC Manager на Android в той же локальной сети.",
            ));
            ui.add_space(8.);
            if self.worker.is_some() {
                self.active(ui, locale);
            } else {
                self.configure(ui, locale, addresses, channel);
            }
        });
    }

    fn configure(
        &mut self,
        ui: &mut Ui,
        l: Locale,
        addresses: &[Ipv4Addr],
        channel: IntegrationClient,
    ) {
        if !self.address.is_some_and(|ip| addresses.contains(&ip)) {
            self.address = addresses.first().copied();
        }
        let Some(ip) = self.address else {
            ui.label(l.text(
                "No local IPv4 connection",
                "Нет подключения к локальной сети IPv4",
            ));
            return;
        };
        self.options(ui, l, ip, addresses);
        self.create(ui, l, channel, ip);
    }
    fn create(&mut self, ui: &mut Ui, l: Locale, channel: IntegrationClient, ip: Ipv4Addr) {
        let trigger = self.tag.is_some() || self.method(ui, l);
        if trigger {
            let access = self.access(ip);
            match Worker::start(channel, access, ui.ctx().clone()) {
                Ok(worker) => self.worker = Some(worker),
                Err(_) => self.update_event(PhoneEvent::Failed),
            }
        }
        if let Some(event) = &self.event {
            ui.label(Self::message(l, event));
        }
    }
    fn access(&mut self, ip: Ipv4Addr) -> Access {
        self.event = None;
        self.retry = None;
        self.direct_only = false;
        Access {
            address: self.address.unwrap_or(ip),
            grants: self.grants,
            password: self.tag.take().or_else(|| {
                (self.mode == Method::Password).then(|| std::mem::take(&mut self.password))
            }),
        }
    }
    fn method(&mut self, ui: &mut Ui, l: Locale) -> bool {
        ui.horizontal(|ui| {
            let code = l.text("One-time code", "Разовый код");
            let password = l.text("Password", "Пароль");
            ui.selectable_value(&mut self.mode, Method::Code, code);
            ui.selectable_value(&mut self.mode, Method::Password, password);
        });
        if self.mode == Method::Password {
            return self.password_input(ui, l);
        }
        self.password.clear();
        ui.weak(l.text(
            "To pair by touch, add the PC Manager record in Device → NFC.",
            "Для подключения касанием добавьте запись PC Manager в «Устройство → NFC».",
        ));
        ui.button(l.text("Create code and QR", "Создать код и QR"))
            .clicked()
    }
    fn password_input(&mut self, ui: &mut Ui, l: Locale) -> bool {
        ui.weak(l.text("Access remains enabled while the manager runs. Reconnect by IP after pairing. Idle timeout 1 hour.","Доступ действует, пока открыт менеджер. Повторный вход по IP. Ожидание до часа."));
        ui.add(
            egui::TextEdit::singleline(&mut self.password)
                .password(true)
                .char_limit(128)
                .hint_text(l.text("At least 12 characters", "От 12 символов")),
        );
        let valid = self.password.chars().count() >= 12
            && self.password.trim() == self.password
            && !self.password.chars().any(char::is_control);
        ui.add_enabled(
            valid,
            egui::Button::new(l.text("Enable access", "Включить доступ")),
        )
        .clicked()
    }
    fn options(&mut self, ui: &mut Ui, l: Locale, ip: Ipv4Addr, addresses: &[Ipv4Addr]) {
        ui.horizontal(|ui| {
            ui.label(l.text("Computer address", "Адрес компьютера"));
            egui::ComboBox::from_id_salt("phone-address")
                .selected_text(ip.to_string())
                .show_ui(ui, |ui| {
                    for value in addresses {
                        ui.selectable_value(&mut self.address, Some(*value), value.to_string());
                    }
                });
        });
        self.permissions(ui, l);
    }
    fn permissions(&mut self, ui: &mut Ui, l: Locale) {
        ui.checkbox(
            &mut self.grants.screen,
            l.text(
                "Share the primary screen and allow taps",
                "Передавать основной экран и разрешить нажатия",
            ),
        );
        ui.checkbox(
            &mut self.grants.power,
            l.text(
                "Allow sleep and shutdown",
                "Разрешить сон и выключение компьютера",
            ),
        );
        ui.weak(l.text("Anyone with the code can control the mouse and keyboard. Only share it with your phone.",
            "Код даёт управление мышью и клавиатурой. Вводите его только на своём телефоне."));
        ui.add_space(8.);
    }
    fn message(l: Locale, event: &PhoneEvent) -> &'static str {
        match event {
            PhoneEvent::TooManyAttempts => l.text(
                "Too many attempts. Start again.",
                "Попытки исчерпаны. Начните заново.",
            ),
            PhoneEvent::Expired => l.text(
                "Access expired. Start again.",
                "Время истекло. Начните заново.",
            ),
            PhoneEvent::Busy => l.text("Another session is active.", "Уже есть активный сеанс."),
            PhoneEvent::Closed => l.text("Phone disconnected.", "Телефон отключён."),
            _ => l.text(
                "Connection failed. Check the network and try again.",
                "Ошибка подключения. Проверьте сеть и повторите попытку.",
            ),
        }
    }
    fn invitation(&self, ui: &mut Ui, l: Locale, pin: &str) {
        if let Some(ip) = self.address {
            ui.label(format!("{}   {ip}", l.text("Address", "Адрес")));
        }
        ui.label(
            egui::RichText::new(
                pin.split_at_checked(5)
                    .map_or_else(|| pin.to_owned(), |(a, b)| format!("{a}  {b}")),
            )
            .monospace()
            .size(28.),
        );
        if let Some(qr) = &self.qr {
            paint_qr(ui, qr);
        }
        ui.weak(l.text(
            "Scan in the Android app or enter the code within two minutes.",
            "Сканируйте в приложении или введите код в течение двух минут.",
        ));
    }
    fn active(&mut self, ui: &mut Ui, l: Locale) {
        match &self.event {
            Some(PhoneEvent::Listening(pin)) => self.invitation(ui, l, pin),
            Some(PhoneEvent::Approval(peer, number)) => self.confirm(ui, l, *peer, *number),
            Some(PhoneEvent::Waiting) => self.waiting(ui, l),
            Some(PhoneEvent::Connected(peer)) => self.connected(ui, l, *peer),
            _ => {
                ui.spinner();
            }
        }
        self.hint(ui, l);
        if ui
            .button(l.text("Stop access", "Остановить доступ"))
            .clicked()
        {
            self.stop();
        }
    }
    fn confirm(&mut self, ui: &mut Ui, l: Locale, peer: Ipv4Addr, number: u32) {
        ui.strong(format!("{}  {peer}", l.text("Phone", "Телефон")));
        ui.label(l.text(
            "Only confirm if the numbers match",
            "Подтвердите, только если на телефоне то же число",
        ));
        ui.heading(format!("{number:06}"));
        if ui
            .button(l.text("Confirm connection", "Подтвердить подключение"))
            .clicked()
            && let Some(tx) = self.worker.as_mut().and_then(|w| w.approval.take())
        {
            let _ = tx.send(());
        }
    }
    fn waiting(&self, ui: &mut Ui, l: Locale) {
        ui.label(if self.mode == Method::Nfc {
            l.text("Confirm on your phone", "Подтвердите на телефоне")
        } else {
            l.text("Waiting for password", "Ожидание подключения по паролю")
        });
        if let Some(ip) = self.address {
            ui.monospace(ip.to_string());
        }
        if self.direct_only {
            ui.label(l.text(
                "Discovery off. Connect by IP.",
                "Поиск отключён. Подключайтесь по IP.",
            ));
        }
    }
    fn hint(&self, ui: &mut Ui, l: Locale) {
        if let Some(left) = self.retry {
            let label = l.text("Attempts left", "Осталось попыток");
            ui.label(format!("{label} {left}"));
        }
        if self.mode == Method::Password {
            ui.weak(l.text(
                "Access continues on other pages. Stop it here.",
                "Доступ активен и в других разделах. Остановить его можно здесь.",
            ));
        } else {
            ui.weak(l.text(
                "Leaving this page ends access. Session limit 1 hour.",
                "При уходе из раздела доступ закроется. Сеанс до часа.",
            ));
        }
    }
    fn connected(&self, ui: &mut Ui, l: Locale, peer: Ipv4Addr) {
        ui.strong(format!("{}   {peer}", l.text("Connected", "Подключено")));
        if self.grants.power {
            ui.label(l.text("Sleep and shutdown allowed", "Сон и выключение разрешены"));
        }
        ui.label(if self.grants.screen {
            l.text("Mouse, keyboard and screen", "Мышь, клавиатура и экран")
        } else {
            l.text("Mouse and keyboard", "Мышь и клавиатура")
        });
    }

    fn receive(&mut self) {
        while let Some(worker) = &self.worker {
            match worker.events.try_recv() {
                Ok(PhoneEvent::DiscoveryFailed) => self.direct_only = true,
                Ok(PhoneEvent::Retry(left)) => self.retry = Some(left),
                Ok(event) => self.update_event(event),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => self.update_event(PhoneEvent::Failed),
            }
        }
    }
    fn update_event(&mut self, event: PhoneEvent) {
        self.qr = None;
        self.retry = None;
        match &event {
            PhoneEvent::Listening(code) => {
                self.qr = self.address.and_then(|ip| invitation_qr(ip, code));
            }
            PhoneEvent::Connected(_) => self.direct_only = true,
            PhoneEvent::Waiting | PhoneEvent::Approval(..) => {}
            _ => {
                self.worker = None;
                self.grants.power = false;
                if self.mode == Method::Nfc {
                    self.mode = Method::Code;
                }
            }
        }
        self.event = Some(event);
    }
}

struct Access {
    address: Ipv4Addr,
    grants: PhoneGrants,
    password: Option<String>,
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

impl Worker {
    fn start(client: IntegrationClient, access: Access, ctx: egui::Context) -> io::Result<Self> {
        let (approve, consent) = oneshot::channel();
        let (stop, cancel) = oneshot::channel();
        let (sender, events) = mpsc::channel();
        thread::Builder::new()
            .name("phone-lease".to_owned())
            .spawn(move || {
                let task = cancel_on_drop(cancel, watch(client, access, &sender, &ctx, consent));
                let result = worker_runtime().and_then(|rt| rt.block_on(task));
                if result.is_err() {
                    let _ = sender.send(PhoneEvent::Failed);
                }
                ctx.request_repaint();
            })?;
        Ok(Self {
            _stop: stop,
            approval: Some(approve),
            events,
        })
    }
}

async fn cancel_on_drop(
    cancel: oneshot::Receiver<()>,
    task: impl Future<Output = io::Result<()>>,
) -> io::Result<()> {
    tokio::select! {
        biased;
        _=cancel=>Ok(()),
        result=task=>result,
    }
}
fn worker_runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}
async fn watch(
    client: IntegrationClient,
    access: Access,
    sender: &mpsc::Sender<PhoneEvent>,
    ctx: &egui::Context,
    mut consent: oneshot::Receiver<()>,
) -> io::Result<()> {
    let mut lease = client
        .phone(access.address, access.grants, access.password)
        .await?;
    loop {
        let event = lease.next_event().await?;
        let pending = matches!(event, PhoneEvent::Approval(..));
        if sender.send(event).is_err() {
            return Ok(());
        }
        ctx.request_repaint();
        if pending {
            tokio::select! {
                result=&mut consent=>{result.map_err(io::Error::other)?;lease.approve().await?;}
                _=lease.next_event()=>return Err(io::ErrorKind::TimedOut.into()),
            }
        }
    }
}
