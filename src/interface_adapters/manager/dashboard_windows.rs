pub use crate::popup_native::place;
use crate::popup_native::{monitor_changed, yield_focus};
use crate::window_windows::{cloak, handle};
use eframe::egui::{Context, ViewportCommand};
use std::{
    io::{self, BufRead},
    num::NonZeroIsize,
    sync::mpsc,
};

pub(crate) struct Popup {
    window: NonZeroIsize,
    commands: mpsc::Receiver<Intent>,
    phase: Phase,
    anchor: Option<[i32; 4]>,
    painted: Option<u64>,
    has_frame: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Preparing,
    Hidden,
    Presenting,
    Visible,
}

enum Intent {
    Toggle([i32; 4]),
    Show([i32; 4]),
    Hide,
}

impl Intent {
    fn parse(line: &str) -> Option<Self> {
        let line = line.strip_suffix('\n')?;
        let mut words = line.split_ascii_whitespace();
        let verb = words.next()?;
        if verb == "hide" {
            return words.next().is_none().then_some(Self::Hide);
        }
        let anchor = Self::coordinates(words)?;
        match verb {
            "toggle" => Some(Self::Toggle(anchor)),
            "show" => Some(Self::Show(anchor)),
            _ => None,
        }
    }
    fn coordinates<'a>(mut words: impl Iterator<Item = &'a str>) -> Option<[i32; 4]> {
        let mut anchor = [0; 4];
        for coordinate in &mut anchor {
            *coordinate = words.next()?.parse().ok()?;
        }
        words.next().is_none().then_some(anchor)
    }
}

impl Popup {
    pub(crate) fn prepare(creation: &eframe::CreationContext<'_>) -> io::Result<Self> {
        let window =
            handle(creation).ok_or_else(|| io::Error::other("dashboard window unavailable"))?;
        let context = creation.egui_ctx.clone();
        let phase = Self::initial_phase(window, &context);
        let (sender, commands) = mpsc::channel();
        std::thread::Builder::new()
            .name("pc-manager-tray-popup-owner".into())
            .spawn(move || listen(&context, sender))?;
        Ok(Self {
            window,
            commands,
            phase,
            anchor: None,
            painted: None,
            has_frame: false,
        })
    }
    fn initial_phase(window: NonZeroIsize, context: &Context) -> Phase {
        if cloak(window, true) {
            context.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
            Phase::Preparing
        } else {
            Phase::Hidden
        }
    }

    pub(crate) fn update(&mut self, context: &Context, frame: &eframe::Frame) {
        loop {
            match self.commands.try_recv() {
                Ok(Intent::Hide) => self.hide(context),
                Ok(Intent::Toggle(_)) if self.is_open() => self.hide(context),
                Ok(Intent::Toggle(anchor) | Intent::Show(anchor)) => {
                    self.show(context, frame, anchor);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    context.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        self.finish_paint(context);
    }
    fn finish_paint(&mut self, context: &Context) {
        if self
            .painted
            .is_some_and(|painted| context.cumulative_frame_nr() > painted)
        {
            self.has_frame = true;
            match self.phase {
                Phase::Preparing => self.phase = Phase::Hidden,
                Phase::Presenting => {
                    self.reveal(context);
                }
                _ => {}
            }
            self.painted = None;
        }
    }

    fn place_at_icon(
        &mut self,
        context: &Context,
        frame: &eframe::Frame,
        anchor: [i32; 4],
    ) -> bool {
        self.anchor = Some(anchor);
        let point = center(anchor);
        let moved_to_another_monitor = monitor_changed(self.window, point);
        let width = moved_to_another_monitor.then(|| {
            dpi::LogicalUnit::new(crate::dashboard::WIDTH)
                .to_physical::<i32>(f64::from(context.pixels_per_point()))
                .0
        });
        place(frame, point, width, None);
        moved_to_another_monitor
    }
    fn show(&mut self, context: &Context, frame: &eframe::Frame, anchor: [i32; 4]) {
        let moved_to_another_monitor = self.place_at_icon(context, frame, anchor);
        if self.phase == Phase::Visible {
            context.send_viewport_cmd(ViewportCommand::Focus);
            return;
        }
        if self.has_frame && self.phase == Phase::Hidden && !moved_to_another_monitor {
            self.reveal(context);
            return;
        }
        self.phase = Phase::Presenting;
        self.painted = None;
        context.send_viewport_cmd(ViewportCommand::Visible(true));
        context.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
    }

    pub(crate) fn hide(&mut self, context: &Context) {
        if self.phase == Phase::Preparing {
            return;
        }
        self.phase = Phase::Hidden;
        self.painted = None;
        if cloak(self.window, true) {
            yield_focus(self.window);
        } else {
            self.has_frame = false;
            context.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn reveal(&mut self, context: &Context) {
        self.phase = Phase::Visible;
        cloak(self.window, false);
        context.send_viewport_cmd(ViewportCommand::Focus);
    }

    pub(crate) fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Presenting | Phase::Visible)
    }

    pub(crate) fn after_ui(&mut self, context: &Context, layout_stable: bool) {
        if matches!(self.phase, Phase::Preparing | Phase::Presenting)
            && self.painted.is_none()
            && layout_stable
            && viewport_at_native_scale(self.window, context)
        {
            self.painted = Some(context.cumulative_frame_nr());
            context.request_repaint();
        }
    }

    pub(crate) fn anchor(&self) -> Option<[i32; 2]> {
        self.anchor.map(center)
    }

    pub(crate) fn pointer_on_icon(&self) -> bool {
        let Some([left, top, right, bottom]) = self.anchor else {
            return false;
        };
        crate::popup_native::cursor_position()
            .is_some_and(|[x, y]| (left..right).contains(&x) && (top..bottom).contains(&y))
    }
}

fn listen(context: &Context, sender: mpsc::Sender<Intent>) {
    let mut pipe = io::stdin().lock();
    let mut line = String::new();
    while pipe.read_line(&mut line).is_ok_and(|count| count != 0) {
        if let Some(intent) = Intent::parse(&line) {
            if sender.send(intent).is_err() {
                return;
            }
            context.request_repaint();
        }
        line.clear();
    }
    drop(sender);
    context.request_repaint();
}
fn viewport_at_native_scale(window: NonZeroIsize, context: &Context) -> bool {
    // Wait for winit's scale event before publishing a frame rendered for a different monitor.
    let dpi = crate::popup_native::dpi(window);
    dpi == 0
        || context.native_pixels_per_point().is_some_and(|scale| {
            dpi::LogicalUnit::new(96.0)
                .to_physical::<u32>(f64::from(scale))
                .0
                == dpi
        })
}

fn center([left, top, right, bottom]: [i32; 4]) -> [i32; 2] {
    [left.midpoint(right), top.midpoint(bottom)]
}
