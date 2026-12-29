use super::{
    Language,
    bridge::{Bridge, Request},
    connection::{Event, Link, Login},
    controls::{self, Action, Mode},
    keyboard::WindowAction,
    pad::Pad,
    tap,
};
use android_activity::AndroidApp;
use egui::{self, Color32, Context, TextureHandle, Ui, vec2};
use phone_protocol::{Command, Grants};

pub(super) struct Mobile {
    locale: Language,
    bridge: Bridge,
    link: Option<Link>,
    ready: Option<Grants>,
    mode: Mode,
    pad: Pad,
    volume: super::volume::Volume,
    display: Display,
    full: bool,
    edges: [i32; 4],
}

fn style(ctx: &Context) {
    ctx.set_visuals(egui::Visuals::dark());
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(8., 10.);
        s.spacing.interact_size.y = 48.;
        s.spacing.button_padding = vec2(8., 7.);
        s.text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(16.));
        s.text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(15.));
        s.visuals.panel_fill = Color32::from_rgb(16, 23, 26);
        s.visuals.faint_bg_color = Color32::from_rgb(29, 40, 44);
        s.visuals.weak_text_color = Some(Color32::from_rgb(171, 193, 194));
        s.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(220, 236, 235);
        s.visuals.widgets.inactive.bg_fill = Color32::from_rgb(37, 49, 53);
        s.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(12);
    });
}
impl Mobile {
    pub fn new(app: AndroidApp, ctx: &Context) -> Self {
        style(ctx);
        Self {
            locale: Language(app.config().language().as_deref() == Some("ru")),
            bridge: Bridge::new(app, ctx),
            link: None,
            ready: None,
            mode: Mode::Pad,
            pad: Pad::default(),
            volume: super::volume::Volume::default(),
            display: Display::default(),
            full: false,
            edges: [0; 4],
        }
    }

    fn end(&mut self, status: i32) {
        self.display = Display::default();
        self.link = None;
        self.ready = None;
        self.mode = Mode::Pad;
        self.pad = Pad::default();
        self.volume = super::volume::Volume::default();
        self.full = false;
        self.bridge.status(status);
    }

    fn requests(&mut self, ctx: &Context) {
        while let Some(request) = self.bridge.next() {
            match request {
                Request::Connect(id, ip, key) => {
                    self.bridge.attempt = id;
                    self.connect(ip, key, ctx);
                }
                Request::Disconnect(id) if id == self.bridge.attempt => self.end(0),
                Request::Confirm(id, number) => self.respond(id, |link| link.confirm(number)),
                Request::Stored(id) => self.respond(id, Link::stored),
                Request::Language(ru) => self.locale = Language(ru),
                other => self.panel_request(other),
            }
        }
    }
    fn respond(&self, id: i32, reply: impl FnOnce(&Link)) {
        if id == self.bridge.attempt
            && let Some(link) = &self.link
        {
            reply(link);
        }
    }
    fn connect(&mut self, ip: std::net::Ipv4Addr, key: Login, ctx: &Context) {
        self.link = None;
        self.ready = None;
        let addr = std::net::SocketAddrV4::new(ip, key.port());
        self.link = Link::start(addr, key, ctx.clone()).ok();
        if self.link.is_none() {
            self.bridge.status(3);
        }
    }
    fn panel_request(&mut self, request: Request) {
        match request {
            Request::Key(key) if self.ready.is_some() => self.send(key),
            Request::Sizes(sizes) => self.pad.sizes = sizes,
            Request::Insets(edges) => self.edges = edges,
            Request::LeaveFullscreen if self.full => {
                self.action(Action::Window(WindowAction::Restore))
            }
            _ => {}
        }
    }
    fn receive(&mut self, ctx: &Context) {
        self.requests(ctx);
        while let Some(event) = self
            .link
            .as_ref()
            .and_then(|link| link.events.try_recv().ok())
        {
            self.on_event(ctx, event);
        }
    }
    fn ready(&mut self, grants: Grants) {
        self.ready = Some(grants);
        self.switch(controls::initial(self.locale, grants));
        if self.ready.is_some() {
            self.bridge.status(1);
        }
    }
    fn on_event(&mut self, ctx: &Context, event: Event) {
        match event {
            Event::Paired(ticket) => self.bridge.remember(ticket),
            Event::Ready(grants) => self.ready(grants),
            Event::Confirm(number) => self
                .bridge
                .status(100 + i32::try_from(number).unwrap_or_default()),
            Event::Unreachable => self.end(2),
            Event::Rejected => self.end(4),
            Event::Volume(state) => self.volume.receive(state),
            Event::Frame => self.update_image(ctx),
            Event::Sent => {}
            Event::Denied => self.bridge.window(WindowAction::Denied),
            Event::Failed => self.end(3),
        }
    }
    fn update_image(&mut self, ctx: &Context) {
        if let Some(frame) = self.link.as_ref().and_then(Link::take_frame)
            && self.mode == Mode::Screen
        {
            self.display.update(ctx, frame);
        }
    }
    fn send(&self, key: Command) {
        let grants = self.ready.unwrap_or_default();
        if matches!(
            key,
            Command::Tap(..) | Command::Text(_) | Command::Enter | Command::Backspace
        ) && !grants.controls.input
        {
            return;
        }
        if matches!(key, Command::Sleep | Command::Shutdown) && !grants.power {
            self.bridge.window(WindowAction::Denied);
        } else if !self.link.as_ref().is_some_and(|link| link.send(key)) {
            self.bridge.window(WindowAction::Busy);
        }
    }
    fn switch(&mut self, next: Mode) {
        if next == self.mode {
            return;
        }
        if self.mode == Mode::Screen || next == Mode::Screen {
            let stream = Command::Stream(next == Mode::Screen);
            if !self.link.as_ref().is_some_and(|link| link.send(stream)) {
                self.end(3);
                return;
            }
            self.display = Display::default();
            self.bridge.window(WindowAction::Reset);
        }
        self.volume = super::volume::Volume::default();
        self.mode = next;
    }
    fn action(&mut self, action: Action) {
        match action {
            Action::Mode(next) => self.switch(next),
            Action::Disconnect => self.end(0),
            Action::Window(window) => {
                match window {
                    WindowAction::Full => self.full = true,
                    WindowAction::Restore => self.full = false,
                    _ => {}
                }
                self.bridge.window(window);
            }
        }
    }
    fn content(&mut self, ui: &mut Ui) {
        let l = self.locale;
        let command = match self.mode {
            Mode::Empty => {
                ui.label(l.no_controls());
                None
            }
            Mode::Pad => self.pad.show(ui, l),
            Mode::Media => controls::media(ui, l, &mut self.volume),
            Mode::Slides => controls::slides(ui, l),
            Mode::Screen => self.screen(ui),
        };
        if let Some(command) = command {
            self.send(command);
        }
    }

    fn screen(&mut self, ui: &mut Ui) -> Option<Command> {
        if !self.full {
            if let Some(action) = controls::screen_tools(ui, self.locale, false, self.ready?) {
                self.action(action);
            }
            return self.display.show(ui);
        }
        self.fullscreen(ui)
    }
    fn fullscreen(&mut self, ui: &mut Ui) -> Option<Command> {
        let overlay = egui::Area::new(egui::Id::unique("screen_tools"))
            .anchor(egui::Align2::RIGHT_TOP, vec2(-10., 10.))
            .order(egui::Order::Foreground)
            .movable(false)
            .show(ui.ctx(), |ui| {
                controls::screen_tools(ui, self.locale, true, self.ready?)
            });
        if let Some(action) = overlay.inner {
            self.action(action);
        }
        let tap = self.display.show(ui);
        let rect = overlay.response.rect;
        let over_tool = ui.input(|i| i.pointer.interact_pos().is_some_and(|p| rect.contains(p)));
        tap.filter(|_| !over_tool)
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    fn margins(&self, ctx: &Context) -> egui::Margin {
        if self.full {
            return egui::Margin::ZERO;
        }
        let [top, right, bottom, left] = self
            .edges
            .map(|n| (n as f32 / ctx.pixels_per_point()).ceil() as i8);
        egui::Margin {
            top: top.saturating_add(6).max(28),
            bottom: bottom.saturating_add(8).max(20),
            left: left.saturating_add(14),
            right: right.saturating_add(14),
        }
    }
}
impl eframe::App for Mobile {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.receive(ui.ctx());
        let Some(grants) = self.ready else {
            return;
        };
        let frame = egui::Frame::central_panel(ui.style()).inner_margin(self.margins(ui.ctx()));
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            if !self.full {
                let header = controls::header(ui, self.locale, grants);
                let tab = controls::tabs(ui, self.locale, grants, self.mode);
                if let Some(action) = header.or(tab) {
                    self.action(action);
                    ui.ctx().request_repaint();
                }
            }
            if self.ready.is_some() {
                self.content(ui);
            }
        });
    }
}
#[derive(Default)]
struct Display {
    texture: Option<TextureHandle>,
}

impl Display {
    fn update(&mut self, ctx: &Context, image: egui::ColorImage) {
        if let Some(texture) = &mut self.texture {
            texture.set(image, egui::TextureOptions::LINEAR);
        } else {
            self.texture = Some(ctx.load_texture("desktop", image, egui::TextureOptions::LINEAR));
        }
    }

    fn show(&mut self, ui: &mut Ui) -> Option<Command> {
        if let Some(texture) = &self.texture {
            let (response, image) = Self::paint(ui, texture);
            if response.clicked()
                && let Some(point) = response.interact_pointer_pos()
                && let Some(click) = tap(image, point)
            {
                ui.ctx().request_repaint();
                return Some(click);
            }
        } else {
            ui.spinner();
        }
        None
    }

    fn paint(ui: &mut Ui, texture: &TextureHandle) -> (egui::Response, egui::Rect) {
        let available = ui.available_size();
        let scale = available / texture.size_vec2();
        let size = texture.size_vec2() * scale.x.min(scale.y);
        let (area, response) = ui.allocate_exact_size(available, egui::Sense::click());
        let image = egui::Rect::from_center_size(area.center(), size);
        ui.painter().image(
            texture.id(),
            image,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::WHITE,
        );

        (response, image)
    }
}
