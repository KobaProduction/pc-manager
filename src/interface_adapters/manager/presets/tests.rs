use super::reorder::{List, collection};
use super::*;
use domain::presets::Catalog;
use tokio::sync::oneshot;
fn pending_draft() -> (Draft, oneshot::Sender<bool>) {
    let mut saved = Catalog::default().starter();
    saved.visible = false;
    let original = Arc::new(vec![saved]);
    let mut presets = original.as_ref().clone();
    presets[0].visible = true;
    let (receipt, result) = tokio::sync::oneshot::channel();
    let draft = Draft {
        revision: 42,
        original,
        presets,
        restoring: false,
        submission: Some(result),
        issue: None,
    };
    (draft, receipt)
}

#[test]
fn rejected_changes_preserve_draft() {
    let (mut draft, receipt) = pending_draft();
    assert!(!draft.accepted());
    assert!(draft.submission.is_some());
    assert!(!draft.dismissible());
    receipt.send(false).unwrap();
    assert!(!draft.accepted());
    assert!(matches!(draft.issue, Some(SubmissionIssue::Rejected)));
    assert!(draft.presets[0].visible);
    assert!(!draft.dismissible());
}
#[test]
fn unconfirmed_changes_preserve_draft() {
    let (mut draft, receipt) = pending_draft();
    drop(receipt);
    assert!(!draft.accepted());
    assert!(matches!(draft.issue, Some(SubmissionIssue::Unconfirmed)));
    assert!(draft.presets[0].visible);
    assert!(!draft.dismissible());

    draft.presets[0].visible = false;
    assert!(draft.dismissible());
}
#[test]
fn confirmed_changes_close_editor() {
    let (mut draft, receipt) = pending_draft();
    receipt.send(true).unwrap();
    assert!(draft.accepted());
}

#[derive(Default)]
struct Lists {
    context: egui::Context,
    first: Vec<u8>,
    second: Vec<u8>,
}
impl Lists {
    fn frame(&mut self, events: Vec<egui::Event>) -> [egui::Id; 2] {
        let mut ids = [egui::Id::NULL; 2];
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(440.0, 360.0),
            )),
            events,
            ..Default::default()
        };
        let output = self.context.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ids[0] = list_ui(ui, 0, &mut self.first);
                ids[1] = list_ui(ui, 1, &mut self.second);
            });
        });
        output.drop_without_applying_deltas();
        ids
    }
    fn gesture(
        &mut self,
        from: (usize, usize),
        to: (usize, usize),
        after: bool,
    ) -> (Vec<u8>, Vec<u8>) {
        let ids = self.frame(vec![]);
        let grip = |list: usize, row: usize| {
            self.context
                .read_response(ids[list].with(("grip", row)))
                .unwrap()
                .rect
        };
        let start = grip(from.0, from.1).center();
        let target = grip(to.0, to.1);
        let end = target.center() + egui::vec2(0.0, if after { 4.0 } else { -4.0 });
        self.frame(vec![egui::Event::PointerMoved(start), button(start, true)]);
        self.frame(vec![egui::Event::PointerMoved(end)]);
        self.frame(vec![button(end, false)]);
        (self.first.clone(), self.second.clone())
    }
}
fn list_ui(ui: &mut Ui, index: usize, list: &mut Vec<u8>) -> egui::Id {
    let id = ui
        .push_id(index, |ui| {
            let id = ui.make_persistent_id("reorder-list");
            draw_list(ui, list);
            id
        })
        .inner;
    ui.separator();
    id
}
fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn drag_inserts_rows_and_ignores_drops_in_other_lists() {
    let mut lists = Lists {
        first: vec![1, 2, 3],
        second: vec![4, 5],
        ..Default::default()
    };
    assert_eq!(
        lists.gesture((0, 0), (0, 2), true),
        (vec![2, 3, 1], vec![4, 5])
    );
    assert_eq!(
        lists.gesture((0, 2), (0, 0), false),
        (vec![1, 2, 3], vec![4, 5])
    );
    assert_eq!(
        lists.gesture((0, 1), (1, 0), false),
        (vec![1, 2, 3], vec![4, 5])
    );
}
fn draw_list(ui: &mut Ui, list: &mut Vec<u8>) {
    let config = List {
        bounds: 0..=8,
        add: "Add",
    };
    collection(
        ui,
        list,
        config,
        || None,
        |ui, value, order| {
            order.row(ui, Locale::system(), |ui| {
                ui.label(value.to_string());
            })
        },
    );
}
