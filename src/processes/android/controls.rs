use super::{
    Language,
    icons::{self, Icon},
    keyboard::WindowAction,
};
use egui::{Button, Color32, RichText, Ui, Vec2, vec2};
use phone_protocol::{Command, Grants};

const MINT: Color32 = Color32::from_rgb(114, 229, 198);
const TEXT: Color32 = Color32::from_rgb(233, 242, 242);
const TILE: Color32 = Color32::from_rgb(33, 47, 51);
const DARK: Color32 = Color32::from_rgb(16, 23, 26);

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Mode {
    #[default]
    Empty,
    Pad,
    Media,
    Slides,
    Screen,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Window(WindowAction),
    Disconnect,
    Mode(Mode),
    Monitor(u8),
}

pub(super) fn header(ui: &mut Ui, l: Language, grants: Grants) -> Option<Action> {
    let mut event = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        ui.spacing_mut().button_padding.x = 2.;
        let caption = if ui.available_width() < 322. {
            "PC Manager"
        } else {
            "Koba PC Manager"
        };
        ui.label(RichText::new(caption).size(18.).strong().color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            event = tools(ui, l, grants);
        });
    });
    event
}
fn tools(ui: &mut Ui, l: Language, grants: Grants) -> Option<Action> {
    let mut event = tool(ui, Icon::Disconnect, l.disconnect()).then_some(Action::Disconnect);
    let actions = [
        (grants.power, Icon::Power, l.power(), WindowAction::Power),
        (
            grants.controls.input,
            Icon::Keyboard,
            l.keyboard(),
            WindowAction::Keyboard,
        ),
    ];
    for (enabled, icon, label, action) in actions {
        if enabled && tool(ui, icon, label) {
            event = Some(Action::Window(action));
        }
    }
    event
}
pub(super) fn tabs(ui: &mut Ui, l: Language, grants: Grants, mode: Mode) -> Option<Action> {
    let count = u8::try_from(modes(l, grants).count()).ok()?;
    if count == 0 {
        return None;
    }
    let n = f32::from(count);
    let mut event = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        ui.spacing_mut().button_padding.x = 2.;
        let w = (ui.available_width() - 4. * (n - 1.)) / n;
        for (m, name) in modes(l, grants) {
            if tab(ui, name, w, m == mode) {
                event = Some(Action::Mode(m));
            }
        }
    });
    event
}
fn modes(l: Language, grants: Grants) -> impl Iterator<Item = (Mode, &'static str)> {
    let c = grants.controls;
    [
        (c.input, Mode::Pad, l.touchpad()),
        (c.media, Mode::Media, l.media()),
        (c.slides, Mode::Slides, l.slides()),
        (grants.screen, Mode::Screen, l.screen()),
    ]
    .into_iter()
    .filter_map(|(allowed, mode, label)| allowed.then_some((mode, label)))
}
pub(super) fn available(l: Language, grants: Grants, current: Mode) -> bool {
    modes(l, grants).any(|(mode, _)| mode == current)
}
pub(super) fn initial(l: Language, grants: Grants) -> Mode {
    modes(l, grants)
        .next()
        .map_or(Mode::Empty, |(mode, _)| mode)
}
fn tab(ui: &mut Ui, name: &str, w: f32, selected: bool) -> bool {
    let (fg, bg) = if selected { (DARK, MINT) } else { (TEXT, TILE) };
    let title = RichText::new(name)
        .size(if w < 75. { 14. } else { 16. })
        .color(fg);
    ui.add(Button::new(title).min_size(vec2(w, 48.)).fill(bg))
        .clicked()
}

fn tool(ui: &mut Ui, icon: Icon, label: &str) -> bool {
    glyph_button(ui, icon, label, Vec2::splat(48.), false)
}

fn glyph_button(ui: &mut Ui, icon: Icon, label: &str, size: Vec2, primary: bool) -> bool {
    let (fg, bg) = if primary { (DARK, MINT) } else { (TEXT, TILE) };
    let response = ui.add(Button::new("").min_size(size).fill(bg).corner_radius(14.));
    let painter = ui.painter();
    icons::draw(painter, response.rect.center(), icon, fg);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    response.on_hover_text(label).clicked()
}

pub(super) fn screen_tools(
    ui: &mut Ui,
    l: Language,
    full: bool,
    grants: Grants,
    display: &mut super::display::Display,
) -> Option<Action> {
    let mut event = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        event = display.tools(ui, l);
        if full && grants.controls.input && tool(ui, Icon::Keyboard, l.keyboard()) {
            event = Some(Action::Window(WindowAction::Keyboard));
        }
        if tool(ui, Icon::Rotate, l.rotate()) {
            event = Some(Action::Window(WindowAction::Rotate));
        }
        if let Some(action) = fullscreen_tool(ui, l, full) {
            event = Some(action);
        }
    });
    event
}
fn fullscreen_tool(ui: &mut Ui, l: Language, full: bool) -> Option<Action> {
    let (icon, label, action) = if full {
        (Icon::Shrink, l.restore(), WindowAction::Restore)
    } else {
        (Icon::Expand, l.full(), WindowAction::Full)
    };
    tool(ui, icon, label).then_some(Action::Window(action))
}

pub(super) fn media(
    ui: &mut Ui,
    l: Language,
    volume: &mut super::volume::Volume,
) -> Option<Command> {
    egui::ScrollArea::vertical()
        .show(ui, |ui| {
            heading(ui, l.playback());
            let playback = trio(ui, playback(l));
            volume_panel(ui, l, volume);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
            playback.or_else(|| volume.next(std::time::Instant::now()))
        })
        .inner
}
type Row = [(Icon, &'static str, Command); 3];
fn playback(l: Language) -> Row {
    [
        (Icon::Previous, l.previous(), Command::PreviousTrack),
        (Icon::PlayPause, l.play(), Command::PlayPause),
        (Icon::Next, l.next(), Command::NextTrack),
    ]
}
fn volume_title(ui: &mut Ui, l: Language, volume: &super::volume::Volume) {
    ui.add_space(12.);
    ui.horizontal(|ui| {
        ui.label(RichText::new(l.volume()).size(18.).strong().color(TEXT));
        let level = volume
            .level()
            .map_or_else(|| "—".to_owned(), |v| format!("{v}%"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(level).size(18.).color(MINT));
        });
    });
}
fn volume_panel(ui: &mut Ui, l: Language, volume: &mut super::volume::Volume) {
    volume_title(ui, l, volume);
    if let Some((_, muted)) = volume.observed {
        ui.horizontal(|ui| {
            if glyph_button(ui, Icon::Mute, l.mute(), Vec2::splat(48.), muted) {
                volume.queue(Command::SetMuted(!muted));
            }
            slider(ui, volume);
        });
    } else if volume.unavailable {
        ui.weak(l.no_audio());
    }
}
fn slider(ui: &mut Ui, volume: &mut super::volume::Volume) {
    let mut value = volume.level().unwrap_or_default();
    ui.spacing_mut().slider_width = ui.available_width();
    ui.visuals_mut().selection.bg_fill = MINT;
    ui.visuals_mut().widgets.inactive.fg_stroke.color = MINT;
    let slider = egui::Slider::new(&mut value, 0..=100)
        .show_value(false)
        .trailing_fill(true);
    let response = ui.add(slider);
    if response.changed() {
        volume.draft = Some(value);
    }
    if !ui.input(|i| i.pointer.primary_down())
        && let Some(n) = volume.draft.take()
    {
        volume.queue(Command::SetVolume(n));
    }
}
fn heading(ui: &mut Ui, label: &str) {
    ui.add_space(12.);
    ui.label(RichText::new(label).size(18.).strong().color(TEXT));
}
fn trio(ui: &mut Ui, buttons: [(Icon, &str, Command); 3]) -> Option<Command> {
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.;
        let size = vec2(w, 88.);
        let mut command = None;
        for (i, (icon, label, key)) in buttons.into_iter().enumerate() {
            if glyph_button(ui, icon, label, size, i == 1) {
                command = Some(key);
            }
        }
        command
    })
    .inner
}
pub(super) fn slides(ui: &mut Ui, l: Language) -> Option<Command> {
    egui::ScrollArea::vertical()
        .show(ui, |ui| {
            heading(ui, l.presentation());
            ui.weak(l.slides_hint());
            let navigation = slide_navigation(ui, l);
            slideshow(ui, l).or(navigation)
        })
        .inner
}

fn slide_navigation(ui: &mut Ui, l: Language) -> Option<Command> {
    let mut command = None;
    ui.horizontal(|ui| {
        let size = vec2(
            (ui.available_width() - ui.spacing().item_spacing.x) / 2.,
            96.,
        );
        if glyph_button(ui, Icon::Left, l.previous(), size, false) {
            command = Some(Command::PreviousSlide);
        }
        if glyph_button(ui, Icon::Right, l.next(), size, true) {
            command = Some(Command::NextSlide);
        }
    });
    command
}
fn slideshow(ui: &mut Ui, l: Language) -> Option<Command> {
    let mut command = None;
    ui.horizontal(|ui| {
        let size = vec2(
            (ui.available_width() - ui.spacing().item_spacing.x) / 2.,
            56.,
        );
        if ui.add(Button::new(l.start()).min_size(size)).clicked() {
            command = Some(Command::StartSlides);
        }
        if ui.add(Button::new(l.end()).min_size(size)).clicked() {
            command = Some(Command::EndSlides);
        }
    });
    command
}
