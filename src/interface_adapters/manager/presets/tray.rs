use super::{Locale, PreferenceView, icon, title};
use crate::controls::Controls;
use domain::{
    controls::Control,
    presets::{self, Button, Preset},
};
use eframe::egui::{self, Ui};

struct Tray<'a> {
    state: &'a PreferenceView,
    controls: &'a mut Controls,
    locale: Locale,
    ready: bool,
}

pub fn dashboard(
    ui: &mut Ui,
    locale: Locale,
    state: &PreferenceView,
    controls: &mut Controls,
    ready: bool,
) {
    let mut tray = Tray {
        state,
        controls,
        locale,
        ready,
    };
    for preset in state.presets.iter().filter(|preset| preset.visible) {
        ui.group(|ui| tray.preset(ui, preset));
    }
}

impl Tray<'_> {
    fn preset(&mut self, ui: &mut Ui, preset: &Preset) {
        let primary = preset.id == presets::STARTER_POWER_ID;
        ui.set_min_width(ui.available_width());
        if self.ready && !self.controls.available() {
            ui.visuals_mut().disabled_alpha = 1.0;
        }
        ui.strong(title(
            self.locale,
            &preset.title,
            preset.default_title,
            primary,
        ));
        for row in preset.buttons.chunks(2) {
            ui.columns(row.len(), |columns| {
                for (cell, button) in columns.iter_mut().zip(row) {
                    self.button(cell, preset, button, primary);
                }
            });
        }
    }
    fn button(&mut self, ui: &mut Ui, preset: &Preset, button: &Button, primary: bool) {
        let caption = title(self.locale, &button.title, button.default_title, primary);
        let active = self.state.active_presets.get(&preset.id);
        let selected = self.ready && self.state.connected && active == Some(&button.id);
        let available =
            self.ready && self.controls.available() && self.state.catalog.plan(button).is_some();
        let control = egui::Button::new((icon(&button.icon), caption))
            .selected(selected)
            .truncate();
        let size = [ui.available_width(), ui.spacing().interact_size.y];
        let response = ui
            .add_enabled_ui(available, |ui| ui.add_sized(size, control))
            .inner;
        if response.on_hover_text(caption).clicked() {
            self.controls.apply(Control::Preset {
                preset_id: preset.id.clone(),
                button_id: button.id.clone(),
            });
        }
    }
}
