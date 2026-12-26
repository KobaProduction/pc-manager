use domain::preferences::{LanguagePreference, ThemePreference};
use eframe::egui::{self, Color32, Theme, Visuals};

#[derive(Clone, Copy, Default)]
pub(crate) struct Locale(bool);

impl Locale {
    pub(crate) fn system() -> Self {
        Self(sys_locale::get_locale().is_some_and(|locale| {
            locale
                .split(['-', '_'])
                .next()
                .is_some_and(|tag| tag.eq_ignore_ascii_case("ru"))
        }))
    }

    pub(crate) fn text<'a>(self, en: &'a str, ru: &'a str) -> &'a str {
        if self.0 { ru } else { en }
    }

    pub(crate) fn with_preference(self, preference: LanguagePreference) -> Self {
        match preference {
            LanguagePreference::System => self,
            LanguagePreference::English => Self(false),
            LanguagePreference::Russian => Self(true),
        }
    }
}

fn dark_visuals() -> Visuals {
    let mut dark = Visuals::dark();
    dark.panel_fill = Color32::from_gray(27);
    dark.extreme_bg_color = Color32::from_gray(19);
    dark.weak_text_color = Some(Color32::from_gray(172));
    dark.widgets.noninteractive.bg_fill = Color32::from_gray(34);
    dark.widgets.noninteractive.bg_stroke.color = Color32::from_gray(71);
    dark.widgets.noninteractive.fg_stroke.color = Color32::from_gray(224);
    dark.widgets.inactive.bg_fill = Color32::from_gray(51);
    dark.widgets.inactive.weak_bg_fill = Color32::from_gray(51);
    dark.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, Color32::from_gray(91));
    dark.widgets.inactive.fg_stroke.color = Color32::from_gray(241);
    dark.selection.bg_fill = Color32::from_gray(221);
    dark.selection.stroke.color = Color32::from_gray(21);
    dark
}

fn light_visuals() -> Visuals {
    let mut light = Visuals::light();
    light.panel_fill = Color32::from_gray(246);
    light.extreme_bg_color = Color32::from_gray(235);
    light.weak_text_color = Some(Color32::from_gray(83));
    light.widgets.noninteractive.fg_stroke.color = Color32::from_gray(46);
    light.widgets.inactive.fg_stroke.color = Color32::from_gray(30);
    light.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, Color32::from_gray(155));
    light.selection.bg_fill = Color32::from_gray(32);
    light.selection.stroke.color = Color32::from_gray(249);
    light
}

pub(crate) fn apply_appearance(context: &egui::Context) {
    context.set_visuals_of(Theme::Dark, dark_visuals());
    context.set_visuals_of(Theme::Light, light_visuals());
    context.all_styles_mut(|style| {
        let widgets = &mut style.visuals.widgets;
        for widget in [
            &mut widgets.noninteractive,
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
            &mut widgets.open,
        ] {
            widget.corner_radius = egui::CornerRadius::same(6);
        }
    });
    apply_style(context, false);
}

pub(crate) fn apply_theme(context: &egui::Context, preference: ThemePreference) {
    let theme = match preference {
        ThemePreference::System => egui::ThemePreference::System,
        ThemePreference::Light => egui::ThemePreference::Light,
        ThemePreference::Dark => egui::ThemePreference::Dark,
    };
    context.set_theme(theme);
}

pub(crate) fn apply_style(context: &egui::Context, classic: bool) {
    context.all_styles_mut(|style| {
        style.spacing.interact_size.y = if classic { 28.0 } else { 32.0 };
        style.spacing.item_spacing.y = if classic { 5.0 } else { 8.0 };
        style.spacing.combo_width = 148.0;
    });
}
