use super::*;
use domain::PerformanceProfile;
use domain::preferences::LanguagePreference;
use eframe::egui::Context;

fn contains_current_rate(shape: &egui::Shape) -> bool {
    match shape {
        egui::Shape::Text(text) => text.galley.text() == "144 Hz",
        egui::Shape::Vec(shapes) => shapes.iter().any(contains_current_rate),
        _ => false,
    }
}

fn screen(height: f32) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(crate::dashboard::WIDTH, height),
        )),
        ..Default::default()
    }
}

#[test]
fn tray_refresh_picker_fits_and_displays_the_observed_rate_outside_the_cycle() {
    let rates: Vec<_> = (60..92).chain([144]).collect();
    for cycle in [&rates[..3], &rates[..32]] {
        let choices = dashboard_rates(144, &rates, cycle);
        assert_eq!(choices.len(), cycle.len() + 1);
        assert_eq!(choices.last(), Some(&144));

        let context = Context::default();
        crate::presentation::apply_appearance(&context);
        let output = context.run_ui(screen(240.0), |ui| refresh_row(ui, &rates, cycle));
        let current_visible = output
            .shapes
            .iter()
            .any(|entry| contains_current_rate(&entry.shape));
        output.drop_without_applying_deltas();
        assert!(current_visible);
    }
}

fn refresh_row(ui: &mut Ui, rates: &[u16], cycle: &[u16]) {
    egui::CentralPanel::default().show(ui, |ui| {
        let available = ui.available_width();
        let row = ui.scope(|ui| {
            dashboard_refresh(
                ui,
                Locale::system().with_preference(LanguagePreference::English),
                144,
                rates,
                cycle,
            )
        });
        assert!(row.inner.is_none());
        assert!(row.response.rect.width() <= available + 0.5);
    });
}

fn snapshot() -> DeviceSnapshot {
    DeviceSnapshot {
        revision: 1,
        profile: None,
        telemetry: Observation::Unsupported,
        firmware_warning: None,
        charge_limit: Observation::Ready(ChargeLimit::Full),
        performance: Observation::Ready(PerformanceProfile::Balanced),
        microphone_muted: Observation::Unsupported,
        internal_display_hz: Observation::Ready(60),
        display_modes: vec![60, 120],
        monitors: Vec::new(),
        energy_saver: Observation::Unsupported,
        vendor_input: InputState::Stopped,
    }
}

fn settings() -> PreferenceSnapshot {
    interprocess_communication::preferences::project_document(&serde_json::json!({
        "schema": 1,
        "revision": 0,
        "ui": {"traySections": ["performance", "refresh"]}
    }))
    .unwrap()
}

struct Fixture {
    context: Context,
    snapshot: DeviceSnapshot,
    settings: PreferenceSnapshot,
}
type Geometry = (egui::Vec2, egui::Rect);

impl Fixture {
    fn render(&self, controls: &mut Controls, tray: bool) -> Geometry {
        let mut geometry = None;
        let output = self.context.run_ui(screen(300.0), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                geometry = Some(self.layout(ui, controls, tray));
            });
        });
        output.drop_without_applying_deltas();
        geometry.unwrap()
    }
    fn layout(&self, ui: &mut Ui, controls: &mut Controls, tray: bool) -> Geometry {
        let locale = Locale::system();
        let (_, slot) = ui.allocate_exact_size(egui::vec2(18.0, 20.0), egui::Sense::hover());
        let screen = if tray {
            Surface::Dashboard(&self.settings)
        } else {
            Surface::Device
        };
        let view = DeviceView {
            snapshot: &self.snapshot,
            health: domain::RuntimeHealth::Ready,
        };
        let body =
            egui::ScrollArea::vertical().show(ui, |ui| controls.show(ui, locale, view, screen));
        controls.paint_feedback(ui, slot, locale);
        (body.content_size, ui.button("Open manager").rect)
    }
}

#[test]
fn command_feedback_preserves_tray_and_device_geometry() {
    for (tray, command) in [
        (
            true,
            FirmwareCommand::Performance(PerformanceProfile::Quiet),
        ),
        (
            false,
            FirmwareCommand::ChargeLimit(ChargeLimit::Protection80),
        ),
    ] {
        assert_stable(tray, &Control::Firmware(command));
    }
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            context: Context::default(),
            snapshot: snapshot(),
            settings: settings(),
        }
    }
}
fn assert_stable(tray: bool, command: &Control) {
    let (requests, mut commands) = mpsc::channel(1);
    let (reply, completed) = desktop::channel();
    let mut controls = Controls {
        requests,
        completed,
        pending: false,
        outcome: None,
        charge_request: false,
    };
    let fixture = Fixture::default();
    let idle = fixture.render(&mut controls, tray);
    controls.apply(command.clone());
    assert_eq!(&commands.try_recv().unwrap(), command);
    assert_eq!(fixture.render(&mut controls, tray), idle);
    reply.send(Outcome::Unconfirmed).unwrap();
    controls.receive();
    assert_eq!(fixture.render(&mut controls, tray), idle);
}

#[test]
fn wmi_outage_removes_only_firmware_actions() {
    let mut state = snapshot();
    let issue = domain::firmware::FirmwareIssue::WmiUnavailable;
    state.charge_limit = Observation::FirmwareError(issue);
    state.performance = Observation::FirmwareError(issue);
    assert!(has_device_controls(&state, false));
    assert!(display_state(&state).is_some());
    state.display_modes.clear();
    assert!(!has_device_controls(&state, false));
    state.performance = Observation::Ready(PerformanceProfile::Balanced);
    assert!(has_device_controls(&state, false));
}
