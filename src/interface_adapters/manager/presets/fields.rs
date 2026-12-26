use super::{
    Locale,
    actions::edit_action,
    icon,
    reorder::{CollectionAction, List, RowOrder, collection, row_icon_size},
    title,
};
use crate::icons::preset_icon_name;
use domain::presets::{self, Action, Button, Preset};
use eframe::egui::{self, Ui};

pub(super) fn row_icon(ui: &mut Ui, glyph: &str) {
    ui.add(
        egui::WidgetAtom::new(icon(glyph))
            .min_size(row_icon_size(ui))
            .align2(egui::Align2::CENTER_CENTER),
    );
}

pub(super) struct Fields<'a> {
    pub locale: Locale,
    pub actions: &'a [(Action, String)],
}

impl Fields<'_> {
    pub fn edit(
        &self,
        ui: &mut Ui,
        preset: &mut Preset,
        order: RowOrder,
    ) -> Option<CollectionAction> {
        let locale = self.locale;
        let primary = preset.id == presets::STARTER_POWER_ID;
        egui::Frame::group(ui.style())
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let reorder = order.row(ui, locale, |ui| {
                    preset_name(ui, locale, preset, primary);
                });
                tray_toggle(ui, locale, &mut preset.visible);
                self.buttons(ui, preset, primary);
                reorder
            })
            .inner
    }

    fn buttons(&self, ui: &mut Ui, preset: &mut Preset, primary: bool) {
        let locale = self.locale;
        let list = List {
            bounds: 2..=8,
            add: locale.text("Add button", "Добавить кнопку"),
        };
        collection(
            ui,
            &mut preset.buttons,
            list,
            || new_button(locale, ""),
            |ui, button, order| self.button(ui, button, order, primary),
        );
    }

    fn button(
        &self,
        ui: &mut Ui,
        button: &mut Button,
        order: RowOrder,
        primary: bool,
    ) -> Option<CollectionAction> {
        let locale = self.locale;
        ui.separator();
        let reorder = order.row(ui, locale, |ui| {
            choose_icon(ui, locale, &mut button.icon);
            let hint = locale.text("Button name", "Название кнопки");
            caption(
                ui,
                locale,
                (&mut button.title, &mut button.default_title),
                hint,
                primary,
            );
        });
        self.actions(ui, button);
        reorder
    }

    fn actions(&self, ui: &mut Ui, button: &mut Button) {
        let locale = self.locale;
        let actions = self.actions;
        let limit = if actions.is_empty() { 0 } else { 8 };
        let list = List {
            bounds: 0..=limit,
            add: locale.text("Add action", "Добавить действие"),
        };
        collection(
            ui,
            &mut button.actions,
            list,
            || actions.first().map(|(action, _)| action.clone()),
            |ui, action, order| edit_action(ui, locale, action, actions, order),
        );
    }
}

fn tray_toggle(ui: &mut Ui, locale: Locale, visible: &mut bool) {
    ui.horizontal(|ui| {
        ui.add_space(row_icon_size(ui).x + ui.spacing().item_spacing.x);
        ui.checkbox(visible, locale.text("Show in tray", "Показывать в трее"));
    });
}

fn choose_icon(ui: &mut Ui, locale: Locale, selected: &mut String) {
    let size = row_icon_size(ui);
    let label = format!(
        "{} · {}",
        locale.text("Choose icon", "Выбрать значок"),
        preset_icon_name(selected, locale),
    );
    let button = ui
        .add(
            egui::Button::new(icon(selected))
                .min_size(size)
                .frame_when_inactive(false),
        )
        .on_hover_text(&label);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label));
    egui::Popup::menu(&button).show(|ui| palette(ui, locale, selected, size));
}
fn palette(ui: &mut Ui, locale: Locale, selected: &mut String, size: egui::Vec2) {
    egui::Grid::new("preset-icon-palette")
        .num_columns(5)
        .show(ui, |ui| {
            for (i, &id) in presets::ICONS.iter().enumerate() {
                if palette_button(ui, locale, id, selected == id, size) {
                    *selected = id.into();
                    ui.close();
                }
                if i % 5 == 4 {
                    ui.end_row();
                }
            }
        });
}
fn palette_button(ui: &mut Ui, locale: Locale, id: &str, active: bool, size: egui::Vec2) -> bool {
    let name = preset_icon_name(id, locale);
    let response = ui
        .add(egui::Button::selectable(active, icon(id)).min_size(size))
        .on_hover_text(name);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), active, name)
    });
    response.clicked()
}

fn caption(ui: &mut Ui, locale: Locale, target: (&mut String, &mut u8), hint: &str, primary: bool) {
    let (text, identity) = target;
    let mut visible = title(locale, text, *identity, primary).to_owned();
    if ui
        .add(
            egui::TextEdit::singleline(&mut visible)
                .desired_width(ui.available_width())
                .align(egui::Align2::LEFT_CENTER)
                .hint_text(hint)
                .char_limit(64),
        )
        .changed()
    {
        *text = visible;
        *identity = 0;
    }
}

pub(super) fn new_preset(locale: Locale) -> Option<Preset> {
    Some(Preset {
        id: id()?,
        title: locale.text("New preset", "Новый пресет").into(),
        visible: false,
        default_title: 0,
        buttons: vec![new_button(locale, " 1")?, new_button(locale, " 2")?],
    })
}

fn new_button(locale: Locale, suffix: &str) -> Option<Button> {
    Some(Button {
        id: id()?,
        title: format!("{}{suffix}", locale.text("Button", "Кнопка")),
        icon: "balanced".into(),
        actions: Vec::new(),
        default_title: 0,
    })
}

fn id() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(format!("{:032x}", u128::from_be_bytes(bytes)))
}
fn preset_name(ui: &mut Ui, locale: Locale, preset: &mut Preset, primary: bool) {
    row_icon(ui, "power");
    let hint = locale.text("Preset name", "Название пресета");
    caption(
        ui,
        locale,
        (&mut preset.title, &mut preset.default_title),
        hint,
        primary,
    );
}
