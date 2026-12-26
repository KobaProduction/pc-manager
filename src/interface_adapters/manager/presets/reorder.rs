use super::{Locale, icon};
use eframe::egui::{self, Ui};

pub(super) struct List<'a> {
    pub bounds: std::ops::RangeInclusive<usize>,
    pub add: &'a str,
}

pub(super) fn collection<T>(
    ui: &mut Ui,
    values: &mut Vec<T>,
    list: List<'_>,
    create: impl Fn() -> Option<T>,
    edit: impl FnMut(&mut Ui, &mut T, RowOrder) -> Option<CollectionAction>,
) {
    let bounds = list.bounds;
    let operation = rows(ui, values, *bounds.start(), edit);
    apply(values, operation);
    if ui
        .add_enabled(values.len() < *bounds.end(), egui::Button::new(list.add))
        .clicked()
        && let Some(value) = create()
    {
        values.push(value);
    }
}

fn rows<T>(
    ui: &mut Ui,
    values: &mut [T],
    minimum: usize,
    mut edit: impl FnMut(&mut Ui, &mut T, RowOrder) -> Option<CollectionAction>,
) -> Option<(usize, CollectionAction)> {
    let count = values.len();
    let list = ui.make_persistent_id("reorder-list");
    let drag = egui::DragAndDrop::payload::<RowDrag>(ui.ctx())
        .filter(|drag| drag.list == list && drag.from < count);
    let mut operation = None;
    for (index, value) in values.iter_mut().enumerate() {
        let order = RowOrder::new(list, index, count, minimum);
        let row = ui.push_id(index, |ui| edit(ui, value, order));
        if let Some(action) = row.inner {
            operation = Some((index, action));
        }
        if let Some(drag) = &drag {
            operation = drag.drop_on(ui, row.response.rect, index).or(operation);
        }
    }
    operation
}
#[derive(Clone, Copy)]
struct RowDrag {
    list: egui::Id,
    from: usize,
}

impl RowDrag {
    fn drop_on(&self, ui: &Ui, row: egui::Rect, index: usize) -> Option<(usize, CollectionAction)> {
        let destination = drop_on_row(ui, row, self.from, index)?;
        Some((self.from, CollectionAction::Move(destination)))
    }
}
fn drop_on_row(ui: &Ui, row: egui::Rect, from: usize, row_index: usize) -> Option<usize> {
    let hit_area = row.expand2(egui::vec2(0.0, ui.spacing().item_spacing.y / 2.0));
    if !ui.is_enabled() || !ui.rect_contains_pointer(hit_area) {
        return None;
    }
    let pointer = ui.input(|input| input.pointer.interact_pos())?;
    let after = pointer.y >= row.center().y;
    let slot = row_index + usize::from(after);
    let destination = slot - usize::from(slot > from);
    if destination == from {
        return None;
    }
    let y = if after { row.bottom() } else { row.top() };
    release_drop(ui, row, y, destination)
}
fn release_drop(ui: &Ui, row: egui::Rect, y: f32, destination: usize) -> Option<usize> {
    ui.painter().hline(
        row.x_range(),
        y,
        egui::Stroke::new(2.0, ui.visuals().hyperlink_color),
    );
    if ui.input(|input| input.pointer.primary_released()) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        Some(destination)
    } else {
        None
    }
}

pub(super) fn scroll_during_drag(ui: &Ui) {
    let viewport = ui.clip_rect();
    if !ui.is_enabled()
        || !egui::DragAndDrop::has_payload_of_type::<RowDrag>(ui.ctx())
        || !ui.rect_contains_pointer(viewport)
    {
        return;
    }
    let delta = ui.input(|input| scroll_delta(input, viewport));
    if delta != 0.0 {
        ui.scroll_with_delta_animation(
            egui::vec2(0.0, delta),
            egui::style::ScrollAnimation::none(),
        );
        ui.request_repaint();
    }
}

fn scroll_delta(input: &egui::InputState, viewport: egui::Rect) -> f32 {
    const EDGE: f32 = 24.0;
    let Some(pointer) = input
        .pointer
        .interact_pos()
        .filter(|_| input.pointer.primary_down())
    else {
        return 0.0;
    };
    let up = (viewport.top() + EDGE - pointer.y).clamp(0.0, EDGE);
    let down = (pointer.y - (viewport.bottom() - EDGE)).clamp(0.0, EDGE);
    (up - down) * 18.0 * input.stable_dt.min(0.05)
}
pub(super) struct RowOrder {
    list: egui::Id,
    index: usize,
    count: usize,
    can_remove: bool,
}

#[derive(Clone, Copy)]
pub(super) enum CollectionAction {
    Move(usize),
    Remove,
}

impl RowOrder {
    fn new(list: egui::Id, index: usize, count: usize, minimum: usize) -> Self {
        Self {
            list,
            index,
            count,
            can_remove: count > minimum,
        }
    }
    pub(super) fn row(
        self,
        ui: &mut Ui,
        locale: Locale,
        fields: impl FnOnce(&mut Ui),
    ) -> Option<CollectionAction> {
        egui::Sides::new()
            .shrink_left()
            .show(ui, fields, |ui| self.show(ui, locale))
            .1
    }

    fn show(self, ui: &mut Ui, locale: Locale) -> Option<CollectionAction> {
        let size = row_icon_size(ui);
        let button = remove_button(ui, locale, size, self.can_remove);
        let movement = self.grip(ui, locale, size);
        if button.clicked() {
            Some(CollectionAction::Remove)
        } else {
            movement
        }
    }

    fn grip(self, ui: &mut Ui, locale: Locale, size: egui::Vec2) -> Option<CollectionAction> {
        let handle = self.handle(ui, locale, size);
        if !handle.enabled() {
            return None;
        }
        handle.dnd_set_drag_payload(RowDrag {
            list: self.list,
            from: self.index,
        });
        if !handle.has_focus() {
            return None;
        }
        ui.painter().rect_stroke(
            handle.rect,
            5,
            ui.visuals().widgets.active.bg_stroke,
            egui::StrokeKind::Inside,
        );
        self.keyboard_move(ui)
    }

    fn handle(&self, ui: &mut Ui, locale: Locale, size: egui::Vec2) -> egui::Response {
        let help = locale.text(
            "Drag to reorder, or use the up and down arrow keys",
            "Перетащите или используйте клавиши вверх и вниз",
        );
        let handle = ui.add_enabled(
            self.count > 1,
            egui::WidgetAtom::new(icon("grip"))
                .id(self.grip_id(self.index))
                .sense(egui::Sense::drag())
                .min_size(size)
                .align2(egui::Align2::CENTER_CENTER),
        );
        let handle = handle
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text(help);
        handle
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, handle.enabled(), help));
        handle
    }
    fn keyboard_move(&self, ui: &mut Ui) -> Option<CollectionAction> {
        let destination = ui.input_mut(|input| {
            if self.index > 0 && input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                Some(self.index - 1)
            } else if self.index + 1 < self.count
                && input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)
            {
                Some(self.index + 1)
            } else {
                None
            }
        })?;
        ui.memory_mut(|memory| memory.request_focus(self.grip_id(destination)));
        Some(CollectionAction::Move(destination))
    }

    fn grip_id(&self, index: usize) -> egui::Id {
        self.list.with(("grip", index))
    }
}

fn remove_button(
    ui: &mut Ui,
    locale: Locale,
    size: egui::Vec2,
    can_remove: bool,
) -> egui::Response {
    let remove = locale.text("Remove", "Удалить");
    let button = ui
        .add_enabled(
            can_remove,
            egui::Button::new(icon("trash"))
                .min_size(size)
                .frame_when_inactive(false),
        )
        .on_hover_text(remove);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, button.enabled(), remove));
    button
}

pub(super) fn row_icon_size(ui: &Ui) -> egui::Vec2 {
    egui::Vec2::splat(ui.spacing().interact_size.y)
}
fn apply<T>(values: &mut Vec<T>, operation: Option<(usize, CollectionAction)>) {
    match operation {
        Some((index, CollectionAction::Move(destination))) => {
            let value = values.remove(index);
            values.insert(destination, value);
        }
        Some((index, CollectionAction::Remove)) => {
            values.remove(index);
        }
        None => {}
    }
}
