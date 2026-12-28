use super::{Manager, Page, PreviewDialog, compact_layout};
use crate::integrations::Section;
use domain::{DeviceSnapshot, shortcuts::InputState};
use eframe::egui::{self, Ui};
use interprocess_communication::{
    Observer, ViewState,
    preferences::{PreferenceObserver, PreferenceView},
};

struct FrameState {
    session: Option<ViewState>,
    preferences: Option<PreferenceView>,
}

impl FrameState {
    fn devices(&self) -> Option<&DeviceSnapshot> {
        match &self.session {
            Some(ViewState::Observing { snapshot, .. }) => Some(snapshot),
            _ => None,
        }
    }
    fn show_hotkeys(&self, page: Page) -> bool {
        page == Page::Hotkeys
            || self
                .devices()
                .is_some_and(|snapshot| snapshot.vendor_input == InputState::Ready)
    }
}

impl eframe::App for Manager {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        #[cfg(any(windows, target_os = "linux"))]
        self.activate(ui.ctx(), frame);
        let state = self.receive(ui.ctx());
        #[cfg(windows)]
        self.phone_tap(ui.ctx());
        self.navigation_panel(ui, state.show_hotkeys(self.page));
        self.select_subscriptions(ui);
        self.central_panel(ui, &state);
        #[cfg(windows)]
        self.reveal_window(ui.ctx());
    }
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}

impl Manager {
    #[cfg(any(windows, target_os = "linux"))]
    fn activate(&mut self, context: &egui::Context, frame: &mut eframe::Frame) {
        use interprocess_communication::activation::Target;
        let Some(instance) = &self.activation else {
            return;
        };
        match instance.next(context, frame) {
            #[cfg(windows)]
            Some(Target::PhoneTap) => self.request_phone_tap(),
            Some(Target::Overview) => self.page = Page::Overview,
            Some(Target::Updates) => {
                if let Some(updates) = &mut self.updates {
                    updates.start_check(context);
                }
                self.page = Page::About;
            }
            Some(Target::Current) | None => {}
        }
    }

    #[cfg(windows)]
    fn reveal_window(&mut self, context: &egui::Context) {
        let appearance_ready =
            self.preference_config.is_none() || self.applied_preferences.is_some();
        if self
            .reveal
            .as_mut()
            .is_some_and(|reveal| reveal.after_ui(context, appearance_ready))
        {
            self.reveal = None;
        }
    }

    fn receive(&mut self, context: &egui::Context) -> FrameState {
        if let Some(controls) = &mut self.controls {
            controls.receive();
        }
        let state = self.observer.as_ref().map(Observer::current);
        let preferences = self.preferences.as_ref().map(PreferenceObserver::current);
        if let Some(snapshot) = preferences.as_ref().and_then(|state| state.snapshot) {
            self.apply_preferences(context, snapshot);
        }
        FrameState {
            session: state,
            preferences,
        }
    }

    fn central_panel(&mut self, ui: &mut Ui, state: &FrameState) {
        let compact = compact_layout(ui.ctx());
        let (horizontal, vertical) = if compact { (16, 11) } else { (20, 16) };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::central_panel(ui.style())
                    .inner_margin(egui::Margin::symmetric(0, vertical)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical()
                    .id_salt(self.page)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.page_content(ui, horizontal, state);
                    });
            });
    }

    fn page_content(&mut self, ui: &mut Ui, horizontal: i8, state: &FrameState) {
        let view = state.session.as_ref();
        let preferences = state.preferences.as_ref();
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(horizontal, 0))
            .show(ui, |ui| match self.page {
                Page::Overview => self.overview(ui, view),
                Page::Device => self.device(ui, view, preferences),
                Page::Hotkeys => self.hotkeys(ui, preferences, state.devices()),
                Page::HomeAssistant => self.integration(ui, Section::HomeAssistant),
                #[cfg(windows)]
                Page::Phone => self.phone_page(ui),
                Page::Mcp => self.integration(ui, Section::Mcp),
                Page::Settings => self.settings(ui, preferences, state.devices()),
                Page::About => self.about(ui, view),
            });
    }

    fn integration(&mut self, ui: &mut Ui, section: Section) {
        if let Some(integrations) = &mut self.integrations {
            if let Some(PreviewDialog::Integration(preview)) = self.preview_dialog
                && integrations.open_preview(section, preview)
            {
                self.preview_dialog = None;
            }
            integrations.show(ui, self.locale, section);
        }
    }
}
