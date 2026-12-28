#[path = "presentation/about.rs"]
mod about;
#[path = "presentation/appearance.rs"]
mod appearance;
#[path = "presentation/device.rs"]
mod device;
#[path = "presentation/frame.rs"]
mod frame;
#[path = "presentation/hotkeys.rs"]
mod hotkeys;
#[path = "presentation/navigation.rs"]
mod navigation;
#[path = "presentation/notifications.rs"]
mod notifications;
#[cfg(windows)]
#[path = "presentation/phone.rs"]
mod phone;
#[path = "presentation/settings.rs"]
mod settings;
#[path = "presentation/status.rs"]
mod status;
#[path = "presentation/widgets.rs"]
mod widgets;

pub(crate) use appearance::{Locale, apply_appearance, apply_style, apply_theme};
pub(crate) use device::profile_text;
pub(crate) use navigation::Page;
pub(crate) use settings::{save_error, submit_change};
pub(crate) use status::connection_label;
pub(crate) use widgets::{compact_layout, detail_rows, device_card, dialog, page_header};

use crate::{controls::Controls, integrations::Integrations, nfc::NfcPanel};
use domain::preferences::PreferenceSnapshot;
use eframe::egui;
use interprocess_communication::{
    Observer, Session, ViewState,
    preferences::{PreferenceChannel, PreferenceObserver},
};

#[derive(Clone, Copy)]
pub(crate) enum PreviewDialog {
    NfcRecords,
    NfcEdit,
    Presets,
    License,
    ResetSettings,
    Integration(crate::integrations::Preview),
}

#[derive(Default)]
pub struct Manager {
    locale: Locale,
    system_locale: Locale,
    page: Page,
    capture_layout: bool,
    preview_dialog: Option<PreviewDialog>,
    session: Option<Session>,
    observer: Option<Observer>,
    connection_error: Option<String>,
    preference_config: Option<PreferenceChannel>,
    preferences: Option<PreferenceObserver>,
    applied_preferences: Option<PreferenceSnapshot>,
    nfc: Option<NfcPanel>,
    integrations: Option<Integrations>,
    #[cfg(windows)]
    phone: phone::Panel,
    controls: Option<crate::controls::Controls>,
    presets: crate::presets::Editor,
    reset_requested: bool,
    license_open: bool,
    #[cfg(any(windows, target_os = "linux"))]
    activation: Option<crate::activation::Instance>,
    #[cfg(any(windows, target_os = "linux"))]
    updates: Option<crate::update::Panel>,
    #[cfg(windows)]
    reveal: Option<crate::window_reveal::Reveal>,
}

impl Manager {
    pub fn new(
        context: &egui::Context,
        session: Option<Session>,
        preferences: Option<PreferenceChannel>,
    ) -> Self {
        apply_appearance(context);
        let system_locale = Locale::system();
        #[cfg(any(windows, target_os = "linux"))]
        let updates = session
            .as_ref()
            .and_then(|session| crate::update::Panel::new(&session.expected_identity().version));
        let mut manager = Self {
            locale: system_locale,
            system_locale,
            session,
            preference_config: preferences,
            #[cfg(any(windows, target_os = "linux"))]
            updates,
            ..Self::default()
        };
        manager.connect(context);
        manager.connect_preferences(context);
        manager
    }

    pub fn ready(&self) -> bool {
        #[cfg(windows)]
        if self.reveal.is_some() {
            return false;
        }
        if self.preview_dialog.is_some() {
            return false;
        }
        if matches!(self.page, Page::HomeAssistant | Page::Mcp)
            && !self
                .integrations
                .as_ref()
                .is_some_and(Integrations::has_state)
        {
            return false;
        }
        self.observer
            .as_ref()
            .is_some_and(|observer| matches!(observer.current(), ViewState::Observing { .. }))
    }

    pub(crate) fn at_page(mut self, page: Page, preview: Option<PreviewDialog>) -> Self {
        self.page = page;
        self.capture_layout = true;
        self.preview_dialog = preview;
        self
    }

    #[cfg(windows)]
    pub(crate) fn prepare_window(&mut self, creation: &eframe::CreationContext<'_>) {
        self.reveal = crate::window_reveal::Reveal::prepare(creation);
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub fn set_activation(&mut self, activation: crate::activation::Instance) {
        self.activation = Some(activation);
    }

    fn connect(&mut self, context: &egui::Context) {
        let Some(session) = &self.session else {
            return;
        };
        let repaint = context.clone();
        match session.observe(move || repaint.request_repaint()) {
            Ok(observer) => {
                self.connection_error = None;
                self.observer = Some(observer);
                self.connect_panels(context);
            }
            Err(error) => self.connection_error = Some(error.to_string()),
        }
    }

    fn connect_panels(&mut self, context: &egui::Context) {
        let Some(session) = &self.session else {
            return;
        };
        self.nfc = session
            .nfc()
            .ok()
            .and_then(|channel| NfcPanel::connect(channel, context.clone()).ok());
        self.integrations = session
            .integrations()
            .ok()
            .and_then(|channel| Integrations::connect(channel, context.clone()).ok());
        self.controls = Controls::for_session(session, context.clone());
    }

    fn connect_preferences(&mut self, context: &egui::Context) {
        let Some(config) = &self.preference_config else {
            return;
        };
        let repaint = context.clone();
        match config.observe(move || repaint.request_repaint()) {
            Ok(observer) => self.preferences = Some(observer),
            Err(error) => self.connection_error = Some(error.to_string()),
        }
    }

    fn apply_preferences(&mut self, context: &egui::Context, snapshot: PreferenceSnapshot) {
        if self.applied_preferences == Some(snapshot) {
            return;
        }
        self.locale = self.system_locale.with_preference(snapshot.language);
        apply_theme(context, snapshot.theme);
        apply_style(context, snapshot.classic_design);
        self.applied_preferences = Some(snapshot);
    }
}
