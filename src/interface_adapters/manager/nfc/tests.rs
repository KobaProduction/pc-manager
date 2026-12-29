use super::*;
use domain::nfc::ndef::Record;

fn panel() -> NfcPanel {
    let state = Snapshot {
        status: Status::Ready,
        writable: true,
        field: Some(false),
        max_content_size: 1_020,
        ..Default::default()
    };
    let mut panel = NfcPanel::new(Client::disconnected());
    panel.draft = Some(Draft::from_snapshot(&state).unwrap());
    panel.state = state;
    panel
}

#[cfg(windows)]
#[test]
fn phone_nfc_dispatches_one_activation_after_initial_snapshot() {
    let mut panel = panel();
    panel.draft = None;
    let mut state = panel.state.clone();
    state.content = domain::nfc::ndef::encode(&[Record::phone(&[17; 32])]).unwrap();
    panel.apply_event(Event::Observed(state.clone()));
    assert!(panel.take_tap().is_none());
    panel.request_phone();
    panel.apply_event(Event::Observed(state.clone()));
    assert_eq!(panel.take_tap(), Some(format!("nfc:{}", "11".repeat(32))));
    panel.apply_event(Event::Observed(state));
    assert!(panel.take_tap().is_none());
}

fn render(context: &Context, panel: &mut NfcPanel, events: Vec<egui::Event>) {
    let input = egui::RawInput {
        events,
        ..Default::default()
    };
    let output = context.run_ui(input, |ui| {
        if panel.form.is_some() {
            panel.show_form(ui.ctx(), Locale::system());
        } else {
            panel.editor(ui.ctx(), Locale::system());
        }
    });
    output.drop_without_applying_deltas();
}
fn escape(pressed: bool) -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn escape_preserves_a_dirty_draft() {
    let mut panel = panel();
    let context = Context::default();
    panel
        .draft
        .as_mut()
        .unwrap()
        .add(Record::text("New text", "en").unwrap())
        .unwrap();
    render(&context, &mut panel, vec![]);
    render(&context, &mut panel, vec![escape(true)]);
    assert!(panel.draft.as_ref().unwrap().dirty());
}

#[test]
fn stale_import_and_export_do_not_modify_the_new_draft() {
    let mut panel = panel();
    panel.begin_edit();
    panel.apply_event(Event::Imported(0, Ok(Some(vec![0xff]))));
    assert!(panel.status.is_none());
    panel.apply_event(Event::Exported(0, Err(Status::Denied)));
    assert!(panel.status.is_none());
    assert!(!panel.draft.unwrap().dirty());
}

#[test]
fn uncertain_write_requires_a_verified_refresh() {
    let mut panel = panel();
    panel.apply_event(Event::Written(Status::UnknownOutcome));
    panel.close();
    assert!(panel.recovery_required);
    panel.apply_event(Event::Refreshed(Snapshot::default()));
    assert!(panel.recovery_required);
    panel.apply_event(Event::Refreshed(panel.state.clone()));
    assert!(!panel.recovery_required);
    assert!(panel.status.is_none());
}

#[test]
fn escape_only_dismisses_unchanged_forms() {
    let mut panel = panel();
    let context = Context::default();
    panel.form = Some(RecordForm::with_text("keep typing"));
    render(&context, &mut panel, vec![]);
    render(&context, &mut panel, vec![escape(true)]);
    assert!(panel.form.as_ref().unwrap().dirty());
    panel.form = Some(RecordForm::default());
    render(&context, &mut panel, vec![escape(false)]);
    render(&context, &mut panel, vec![escape(true)]);
    assert!(panel.form.is_none());
}

#[cfg(windows)]
#[test]
fn phone_import_follows_tag_changes_without_writing_or_rotating_on_field_events() {
    use domain::nfc::pairing::Setup;
    let mut panel = NfcPanel::new(Client::disconnected());
    let mut state = self::panel().state;
    panel.observe(state.clone());
    let Ok(Setup::Pending(_, request)) = &panel.pairing else {
        panic!("no default record");
    };
    let imported = request.content.clone();
    assert!(!panel.busy() && panel.status.is_none() && panel.state.content.is_empty());
    state.field = Some(true);
    panel.observe(state.clone());
    assert!(matches!(&panel.pairing, Ok(Setup::Pending(_, next)) if next.content == imported));
    state.content = imported;
    panel.observe(state);
    assert!(matches!(panel.pairing, Ok(Setup::Ready)));
}
