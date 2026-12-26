use std::sync::Arc;

use domain::presets::{self, Preset};
use eframe::egui::{self, Ui};
use interprocess_communication::preferences::{PreferenceObserver, PreferenceView, PresetReceipt};
use tokio::sync::oneshot::error::TryRecvError;

use crate::{
    icons::icon,
    presentation::{Locale, dialog},
};
#[path = "../../../assets/preset_captions.rs"]
mod preset_captions;

#[path = "presets/actions.rs"]
mod actions;
#[path = "presets/editor.rs"]
mod editor;
#[path = "presets/fields.rs"]
mod fields;
#[path = "presets/reorder.rs"]
mod reorder;
#[cfg(test)]
#[path = "presets/tests.rs"]
mod tests;
#[cfg(any(windows, target_os = "linux"))]
#[path = "presets/tray.rs"]
mod tray;
#[cfg(any(windows, target_os = "linux"))]
pub use tray::dashboard;

#[derive(Default)]
pub struct Editor {
    draft: Option<Draft>,
}

struct Draft {
    revision: u64,
    original: Arc<Vec<Preset>>,
    presets: Vec<Preset>,
    restoring: bool,
    submission: Option<PresetReceipt>,
    issue: Option<SubmissionIssue>,
}

enum SubmissionIssue {
    Busy,
    Rejected,
    Unconfirmed,
}

impl Editor {
    pub(crate) fn open(&mut self, state: &PreferenceView, revision: u64) {
        self.draft = Some(Draft {
            revision,
            original: Arc::clone(&state.presets),
            presets: state.presets.as_ref().clone(),
            restoring: false,
            submission: None,
            issue: None,
        });
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        locale: Locale,
        state: &PreferenceView,
        observer: &PreferenceObserver,
    ) {
        let Some(snapshot) = state.snapshot else {
            return;
        };
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong(locale.text("Tray presets", "Пресеты трея"));
            let edit = egui::Button::new(locale.text("Edit presets", "Редактировать"));
            if ui.add_enabled(!state.pending, edit).clicked() {
                self.open(state, snapshot.revision);
            }
        });
        for preset in state.presets.iter() {
            preview(ui, locale, preset);
        }
        self.show_draft(ui, locale, state, observer);
    }

    pub(crate) fn show_draft(
        &mut self,
        ui: &Ui,
        locale: Locale,
        state: &PreferenceView,
        observer: &PreferenceObserver,
    ) {
        if let Some(draft) = &mut self.draft
            && draft.show(ui, locale, state, observer)
        {
            self.draft = None;
        }
    }
}

#[derive(Clone, Copy)]
enum EditorAction {
    Keep,
    Close,
    Restore,
    Back,
    Submit,
}

impl Draft {
    fn show(
        &mut self,
        ui: &Ui,
        locale: Locale,
        state: &PreferenceView,
        observer: &PreferenceObserver,
    ) -> bool {
        if self.accepted() {
            return true;
        }
        let revision = state.snapshot.filter(|snapshot| {
            state.connected && snapshot.revision >= self.revision && state.presets == self.original
        });
        let pending = self.submission.is_some();
        let ready = revision.is_some() && !state.pending && !pending;
        let action = if self.restoring {
            self.restore_dialog(ui, locale, state, ready)
        } else {
            self.editor(ui, locale, state, ready)
        };
        let revision = revision.map(|snapshot| snapshot.revision);
        self.handle_action(action, ui, revision, observer)
    }
    fn handle_action(
        &mut self,
        action: EditorAction,
        ui: &Ui,
        revision: Option<u64>,
        observer: &PreferenceObserver,
    ) -> bool {
        match action {
            EditorAction::Keep => {}
            EditorAction::Close => return true,
            EditorAction::Restore => self.restoring = true,
            EditorAction::Back => self.restoring = false,
            EditorAction::Submit => {
                if let Some(revision) = revision {
                    self.submit(revision, observer);
                    ui.request_repaint();
                }
            }
        }
        false
    }
    fn submit(&mut self, revision: u64, observer: &PreferenceObserver) {
        self.submission = if self.restoring {
            observer.reset_presets(revision)
        } else {
            observer.save_presets(revision, self.presets.clone())
        };
        self.issue = self.submission.is_none().then_some(SubmissionIssue::Busy);
    }
    fn accepted(&mut self) -> bool {
        let Some(submission) = &mut self.submission else {
            return false;
        };
        let issue = match submission.try_recv() {
            Ok(true) => return true,
            Ok(false) => SubmissionIssue::Rejected,
            Err(TryRecvError::Closed) => SubmissionIssue::Unconfirmed,
            Err(TryRecvError::Empty) => return false,
        };
        self.submission = None;
        self.issue = Some(issue);
        false
    }

    fn dismissible(&self) -> bool {
        self.submission.is_none() && self.presets == *self.original
    }
}
fn preview(ui: &mut Ui, locale: Locale, preset: &Preset) {
    let primary = preset.id == presets::STARTER_POWER_ID;
    ui.horizontal_wrapped(|ui| {
        ui.strong(title(locale, &preset.title, preset.default_title, primary));
        for button in &preset.buttons {
            ui.add(
                egui::WidgetAtom::new((
                    icon(&button.icon),
                    title(locale, &button.title, button.default_title, primary),
                ))
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
        }
    });
}
fn title(locale: Locale, text: &str, identity: u8, primary: bool) -> &str {
    preset_captions::default_caption(primary, identity)
        .map_or(text, |(english, russian)| locale.text(english, russian))
}
