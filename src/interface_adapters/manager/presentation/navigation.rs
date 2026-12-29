use super::{Locale, Manager, compact_layout};
use crate::integrations::Section;
use eframe::egui::{self, Ui};
use interprocess_communication::battery::BatteryView;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Page {
    #[default]
    Overview,
    Device,
    Hotkeys,
    #[cfg(windows)]
    Phone,
    HomeAssistant,
    Mcp,
    Settings,
    About,
}

impl Page {
    fn title(self, locale: Locale) -> &'static str {
        match self {
            Page::Overview => locale.text("Overview", "Обзор"),
            Page::Device => locale.text("Device", "Устройство"),
            Page::Hotkeys => locale.text("Hotkeys", "Хоткеи"),
            #[cfg(windows)]
            Page::Phone => locale.text("Phone", "Телефон"),
            Page::Mcp => "MCP",
            Page::HomeAssistant => "Home Assistant",
            Page::Settings => locale.text("Settings", "Настройки"),
            Page::About => locale.text("About", "О программе"),
        }
    }

    fn integration(self) -> Option<Section> {
        match self {
            Page::HomeAssistant => Some(Section::HomeAssistant),
            Page::Mcp => Some(Section::Mcp),
            _ => None,
        }
    }

    fn battery_view(self, minimized: bool) -> BatteryView {
        if self == Self::Device && !minimized {
            BatteryView::Detail
        } else {
            BatteryView::Background
        }
    }
}

impl Manager {
    pub(super) fn select_subscriptions(&mut self, ui: &Ui) {
        let minimized = ui.input(|input| input.viewport().minimized) == Some(true);
        let visible = !self.capture_layout && !minimized;
        #[cfg(windows)]
        if self.page != Page::Phone || !visible {
            self.phone.leave();
        }
        if let Some(observer) = &self.observer {
            observer.battery_view(self.page.battery_view(minimized));
        }
        if let Some(integrations) = &mut self.integrations {
            integrations.select(self.page.integration(), visible);
        }
    }

    const PAGES: &[Page] = &[
        Page::Overview,
        Page::Device,
        Page::Hotkeys,
        #[cfg(windows)]
        Page::Phone,
        Page::Mcp,
        Page::HomeAssistant,
        Page::Settings,
        Page::About,
    ];
    fn pages(&self, shortcuts: bool) -> Vec<(Page, &'static str)> {
        Self::PAGES
            .iter()
            .copied()
            .filter(|page| match page {
                #[cfg(windows)]
                Page::Phone => self.integrations.is_some(),
                Page::Settings => self.preference_config.is_some(),
                Page::Hotkeys => shortcuts,
                Page::HomeAssistant | Page::Mcp => self.integrations.is_some(),
                _ => true,
            })
            .map(|page| (page, page.title(self.locale)))
            .collect()
    }

    fn navigation(&mut self, ui: &mut Ui, shortcuts: bool) {
        ui.add_space(4.0);
        for (page, label) in self.pages(shortcuts) {
            let button = egui::Button::selectable(self.page == page, label)
                .min_size(egui::vec2(ui.available_width(), 31.0));
            if ui.add(button).clicked() {
                self.page = page;
            }
        }
    }
    fn compact_navigation(&mut self, ui: &mut Ui, shortcuts: bool) {
        let pages = self.pages(shortcuts);
        let current = pages.iter().find(|(page, _)| *page == self.page);
        egui::ComboBox::from_id_salt("koba-pages")
            .width(112.0)
            .truncate()
            .selected_text(current.map_or("", |(_, label)| *label))
            .show_ui(ui, |ui| {
                for (page, label) in pages {
                    ui.selectable_value(&mut self.page, page, label);
                }
            });
    }

    pub(super) fn navigation_panel(&mut self, ui: &mut Ui, shortcuts: bool) {
        let compact = compact_layout(ui.ctx());
        #[cfg(windows)]
        crate::window_caption::caption(ui, self.locale, |ui| {
            if compact {
                ui.add_space(10.0);
                self.compact_navigation(ui, shortcuts);
            }
        });
        if compact {
            #[cfg(not(windows))]
            egui::Panel::top("koba-compact-navigation")
                .show(ui, |ui| self.compact_navigation(ui, shortcuts));
        } else {
            self.sidebar(ui, shortcuts);
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, shortcuts: bool) {
        egui::Panel::left("koba-navigation")
            .resizable(false)
            .exact_size(166.0)
            .frame(
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .inner_margin(10.0),
            )
            .show(ui, |ui| self.navigation(ui, shortcuts));
    }
}

#[cfg(test)]
mod tests {
    use super::{Manager, Page};

    #[test]
    fn unavailable_pages_are_hidden_without_a_session() {
        let manager = Manager::default();
        let pages = |shortcuts| {
            manager
                .pages(shortcuts)
                .into_iter()
                .map(|(page, _)| page)
                .collect::<Vec<_>>()
        };
        assert_eq!(pages(false), [Page::Overview, Page::Device, Page::About]);
        assert_eq!(
            pages(true),
            [Page::Overview, Page::Device, Page::Hotkeys, Page::About]
        );
    }
}
