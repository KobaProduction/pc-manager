use eframe::egui::{self, RichText, Ui};

pub(crate) fn page_header<R>(ui: &mut Ui, title: &str, action: impl FnOnce(&mut Ui) -> R) -> R {
    let (_, action) = egui::Sides::new().shrink_left().truncate().show(
        ui,
        |ui| {
            ui.add(egui::Label::new(RichText::new(title).size(25.0).strong()).truncate())
                .on_hover_text(title)
        },
        action,
    );
    ui.add_space((12.0 - ui.spacing().item_spacing.y).max(0.0));
    action
}

pub(crate) fn detail_rows<'a>(
    ui: &mut Ui,
    id: &str,
    rows: impl IntoIterator<Item = (&'a str, impl Into<egui::WidgetText>)>,
) {
    egui::Grid::new(id)
        .num_columns(2)
        .min_col_width(0.0)
        .min_row_height(0.0)
        .max_col_width((ui.available_width() - 16.0).max(0.0) / 2.0)
        .spacing([16.0, 6.0])
        .show(ui, |ui| {
            for (label, value) in rows {
                ui.add(egui::Label::new(label).wrap());
                ui.add(egui::Label::new(value.into()).wrap());
                ui.end_row();
            }
        });
}

pub(crate) fn device_card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    let padding = if compact_layout(ui.ctx()) { 12.0 } else { 14.0 };
    egui::Frame::group(ui.style())
        .inner_margin(padding)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            content(ui)
        })
        .inner
}

pub(super) fn dialog_footer<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    ui.separator();
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), content)
        .inner
}

pub(crate) fn dialog<R>(
    context: &egui::Context,
    id: &str,
    width: f32,
    body: impl FnOnce(&mut Ui) -> R,
) -> egui::ModalResponse<R> {
    let id = egui::Id::unique(id);
    egui::Modal::new(id)
        .area(egui::Modal::default_area(id).fade_in(false))
        .frame(egui::Frame::popup(&context.global_style()).inner_margin(16))
        .show(context, |ui| {
            ui.set_width(width.min((context.content_rect().width() - 56.0).max(0.0)));
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            body(ui)
        })
}

pub(crate) fn compact_layout(context: &egui::Context) -> bool {
    context.content_rect().width() < 650.0
}
