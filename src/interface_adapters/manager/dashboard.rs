use domain::{
    RuntimeHealth,
    preferences::{PreferenceSnapshot, TraySections},
};
use eframe::egui::{self, Context, Ui};
use interprocess_communication::{
    Observer, Session, ViewState,
    battery::BatteryView,
    preferences::{PreferenceChannel, PreferenceObserver, PreferenceView},
};

use crate::controls::{Controls, DeviceView, Surface};
use crate::presentation::{Locale, apply_appearance, apply_style, apply_theme, connection_label};
pub(crate) const WIDTH: f32 = 420.0;
const SIDE_PADDING: i8 = 14;

pub(crate) struct Launch {
    pub open_manager: Box<dyn Fn() -> bool>,
    pub capture: Option<crate::capture::Capture>,
    #[cfg(windows)]
    pub anchor: Option<[i32; 2]>,
}

struct PanelState {
    locale: Locale,
    devices: Option<ViewState>,
    preferences: Option<PreferenceView>,
}
impl PanelState {
    fn settings(&self) -> Option<&PreferenceSnapshot> {
        self.preferences.as_ref()?.snapshot.as_ref()
    }
    fn ready(&self) -> bool {
        self.settings().is_some() && matches!(self.devices, Some(ViewState::Observing { .. }))
    }

    fn header(&self, ui: &mut Ui, version: &str) -> egui::Response {
        let sections = self
            .settings()
            .map_or_else(TraySections::default, |s| s.tray_sections);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Koba PC Manager").size(14.0).strong());
            ui.label(egui::RichText::new(version).size(11.0).weak());
            let (_, feedback) =
                ui.allocate_exact_size(egui::vec2(18.0, 20.0), egui::Sense::hover());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                crate::dashboard_indicators::show(ui, self.locale, self.devices.as_ref(), sections);
            });
            feedback
        })
        .inner
    }
    fn body(&self, ui: &mut Ui, controls: Option<&mut Controls>) {
        let Some(ViewState::Observing {
            snapshot, health, ..
        }) = &self.devices
        else {
            self.warning(ui);
            return;
        };
        if *health != RuntimeHealth::Ready || snapshot.firmware_issue().is_some() {
            self.warning(ui);
        } else if let Some(control) = controls.as_deref() {
            control.show_error(ui, self.locale);
        }
        if let Some(control) = controls {
            let health = *health;
            let view = DeviceView { snapshot, health };
            self.controls(ui, control, view);
        }
    }

    fn warning(&self, ui: &mut Ui) {
        let message = connection_label(self.locale, self.devices.as_ref());
        ui.colored_label(ui.visuals().error_fg_color, message);
    }

    fn controls(&self, ui: &mut Ui, controls: &mut Controls, device: DeviceView<'_>) {
        let Some(view) = &self.preferences else {
            return;
        };
        let Some(settings) = &view.snapshot else {
            return;
        };
        let ready =
            device.health == RuntimeHealth::Ready && !device.snapshot.firmware_write_blocked();
        crate::presets::dashboard(ui, self.locale, view, controls, ready);
        controls.show(ui, self.locale, device, Surface::Dashboard(settings));
    }
}

pub struct Dashboard {
    devices: Option<Observer>,
    controls: Option<crate::controls::Controls>,
    preferences: Option<PreferenceObserver>,
    applied: Option<PreferenceSnapshot>,
    launch: Launch,
    system_locale: Locale,
    version: String,
    was_focused: bool,
    #[cfg(windows)]
    popup: Option<crate::dashboard_windows::Popup>,
    dimensions: Option<(f32, f32)>,
}

impl Dashboard {
    pub fn connect(
        context: &Context,
        session: &Session,
        preferences: &PreferenceChannel,
        launch: Launch,
    ) -> Self {
        apply_appearance(context);
        let repaint = || {
            let context = context.clone();
            move || context.request_repaint()
        };
        Self {
            devices: session.observe(repaint()).ok(),
            controls: Controls::for_session(session, context.clone()),
            preferences: preferences.observe(repaint()).ok(),
            applied: None,
            launch,
            system_locale: Locale::system(),
            version: session.expected_identity().version.clone(),
            was_focused: false,
            #[cfg(windows)]
            popup: None,
            dimensions: None,
        }
    }

    #[cfg(windows)]
    pub(crate) fn with_popup(mut self, popup: crate::dashboard_windows::Popup) -> Self {
        self.popup = Some(popup);
        self
    }

    fn dismiss(&mut self, context: &Context) {
        self.was_focused = false;
        #[cfg(windows)]
        if let Some(popup) = &mut self.popup {
            popup.hide(context);
            return;
        }
        context.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    #[cfg(windows)]
    fn visibility(&mut self, context: &Context, frame: &eframe::Frame) -> bool {
        if let Some(popup) = &mut self.popup {
            popup.update(context, frame);
            return popup.is_open();
        }
        true
    }

    fn observe_battery(&self, visible: bool) {
        if let Some(devices) = &self.devices {
            let sections = self
                .preferences
                .as_ref()
                .and_then(|prefs| prefs.current().snapshot)
                .map_or_else(TraySections::default, |state| state.tray_sections);
            devices.battery_view(if visible && (sections.has(2) || sections.has(3)) {
                BatteryView::Dashboard
            } else {
                BatteryView::Background
            });
        }
    }

    fn focus(&mut self, ui: &Ui) {
        if self.launch.capture.is_none()
            && let Some(focused) = ui.input(|input| input.viewport().focused)
        {
            #[cfg(windows)]
            let icon_owns_click = self
                .popup
                .as_ref()
                .is_some_and(crate::dashboard_windows::Popup::pointer_on_icon);
            #[cfg(not(windows))]
            let icon_owns_click = false;
            if self.was_focused && !focused && !icon_owns_click {
                self.dismiss(ui.ctx());
            }
            self.was_focused = focused;
        }
    }

    fn state(&mut self, context: &Context) -> PanelState {
        let view = self.preferences.as_ref().map(PreferenceObserver::current);
        let preferences = view.as_ref().and_then(|view| view.snapshot);
        let locale = preferences.map_or(self.system_locale, |state| {
            self.system_locale.with_preference(state.language)
        });
        if self.applied != preferences {
            if let Some(state) = preferences {
                apply_theme(context, state.theme);
                apply_style(context, state.classic_design);
            }
            self.applied = preferences;
        }
        PanelState {
            locale,
            preferences: view,
            devices: self.devices.as_ref().map(Observer::current),
        }
    }

    fn content(&mut self, ui: &mut Ui, state: &PanelState) -> f32 {
        let top = ui.cursor().top();
        let feedback = state.header(ui, &self.version);
        ui.add(egui::Separator::default().grow(f32::from(SIDE_PADDING)));
        let body_top = ui.cursor().top();
        let footer = 36.0 + ui.spacing().item_spacing.y;
        let body = egui::ScrollArea::vertical()
            .max_height((ui.available_height() - footer).clamp(0.0, 280.0))
            .show(ui, |ui| state.body(ui, self.controls.as_mut()));
        if let Some(controls) = &self.controls {
            controls.paint_feedback(ui, feedback, state.locale);
        }
        self.footer(ui, state.locale);
        (body_top - top + body.content_size.y.min(280.0) + footer + 24.0)
            .clamp(94.0, 378.0)
            .ceil()
    }

    fn footer(&mut self, ui: &mut Ui, locale: Locale) {
        ui.add_space(6.0);
        if ui
            .add_sized(
                [ui.available_width(), 28.0],
                egui::Button::new(locale.text("Open manager", "Открыть менеджер")),
            )
            .clicked()
            && (self.launch.open_manager)()
        {
            self.dismiss(ui.ctx());
        }
    }

    fn finish_frame(&mut self, ui: &Ui, frame: &eframe::Frame, desired: f32, ready: bool) {
        let dimensions = (desired, ui.ctx().pixels_per_point());
        let layout_stable = self.dimensions == Some(dimensions);
        if !layout_stable {
            self.resize(ui.ctx(), frame, dimensions);
            ui.ctx().request_repaint();
        }
        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.dismiss(ui.ctx());
        }
        #[cfg(windows)]
        if let Some(popup) = &mut self.popup {
            popup.after_ui(ui.ctx(), layout_stable);
        }
        if let Some(capture) = &mut self.launch.capture {
            capture.frame(ui.ctx(), layout_stable && ready);
        }
    }

    #[cfg(windows)]
    fn anchor(&self) -> Option<[i32; 2]> {
        self.popup
            .as_ref()
            .and_then(crate::dashboard_windows::Popup::anchor)
            .or(self.launch.anchor)
    }

    fn resize(&mut self, context: &Context, frame: &eframe::Frame, dimensions: (f32, f32)) {
        self.dimensions = Some(dimensions);
        let height = dimensions.0;
        #[cfg(windows)]
        if let Some(anchor) = self.anchor() {
            let scale = f64::from(dimensions.1);
            let size = dpi::LogicalSize::new(WIDTH, height).to_physical::<i32>(scale);
            crate::dashboard_windows::place(frame, anchor, Some(size.width), Some(size.height));
            return;
        }
        #[cfg(not(windows))]
        let _ = frame;
        context.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(WIDTH, height)));
    }
}

impl eframe::App for Dashboard {
    fn logic(&mut self, context: &Context, frame: &mut eframe::Frame) {
        #[cfg(windows)]
        let visible = self.visibility(context, frame);
        #[cfg(not(windows))]
        let visible = {
            let _ = (context, frame);
            true
        };
        if !visible {
            self.was_focused = false;
        }
        if let Some(controls) = &mut self.controls {
            controls.receive();
        }
        self.observe_battery(visible);
    }
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.focus(ui);
        let state = self.state(ui.ctx());
        let desired = egui::CentralPanel::default()
            .frame(
                egui::Frame::central_panel(ui.style())
                    .inner_margin(egui::Margin::symmetric(SIDE_PADDING, 11)),
            )
            .show(ui, |ui| self.content(ui, &state))
            .inner;
        self.finish_frame(ui, frame, desired, state.ready());
    }
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::{
        ChargeLimit, DeviceSnapshot, Observation, firmware::FirmwareIssue,
        preferences::LanguagePreference,
    };

    fn read_only_snapshot() -> DeviceSnapshot {
        DeviceSnapshot {
            revision: 1,
            profile: None,
            telemetry: Observation::Unsupported,
            firmware_warning: Some(FirmwareIssue::WriteDenied),
            charge_limit: Observation::Ready(ChargeLimit::Full),
            performance: Observation::Unsupported,
            microphone_muted: Observation::Unsupported,
            internal_display_hz: Observation::Unsupported,
            display_modes: Vec::new(),
            monitors: Vec::new(),
            energy_saver: Observation::Unsupported,
            vendor_input: domain::shortcuts::InputState::Stopped,
        }
    }
    #[test]
    fn tray_shows_firmware_warning_without_hover_or_write() {
        let snapshot = read_only_snapshot();
        let panel = PanelState {
            locale: Locale::default().with_preference(LanguagePreference::Russian),
            devices: Some(ViewState::Observing {
                snapshot,
                health: RuntimeHealth::Ready,
                refresh: interprocess_communication::RefreshState::Idle,
            }),
            preferences: None,
        };
        let output = Context::default().run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| panel.body(ui, None));
        });
        assert!(output.shapes.iter().any(|entry| matches!(&entry.shape,egui::Shape::Text(t) if t.galley.text().contains("BIOS доступен только для чтения"))));
        output.drop_without_applying_deltas();
    }

    #[test]
    fn charge_warning_tracks_actual_current_even_with_a_matching_bios_limit() {
        let mut state = read_only_snapshot();
        state.firmware_warning = None;
        state.telemetry = Observation::Ready(charging_sample());
        assert_eq!(state.firmware_issue(), None);
        state.charge_limit = Observation::Ready(ChargeLimit::Protection80);
        assert_eq!(
            state.firmware_issue(),
            Some(FirmwareIssue::ChargingPastLimit)
        );
        if let Observation::Ready(battery) = &mut state.telemetry {
            battery.rate_w = Some(0.0);
        }
        assert_eq!(state.firmware_issue(), None);
    }
    fn charging_sample() -> domain::BatteryTelemetry {
        domain::BatteryTelemetry {
            online: Some(true),
            charging: Some(true),
            discharging: Some(false),
            percent: Some(91),
            rate_w: Some(20.0),
            voltage: None,
            full_wh: None,
            remaining_wh: None,
            design_wh: None,
        }
    }
}
