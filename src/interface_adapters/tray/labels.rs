use domain::preferences::LanguagePreference;
use interprocess_communication::preferences::PreferenceObserver;

pub fn russian_system() -> bool {
    sys_locale::get_locale().is_some_and(|locale| {
        locale
            .split(['-', '_'])
            .next()
            .is_some_and(|language| language.eq_ignore_ascii_case("ru"))
    })
}

pub fn russian(preferences: Option<&PreferenceObserver>, system: bool) -> bool {
    let language = preferences
        .and_then(|prefs| prefs.current().snapshot)
        .map_or(LanguagePreference::System, |state| state.language);
    match language {
        LanguagePreference::Russian => true,
        LanguagePreference::English => false,
        LanguagePreference::System => system,
    }
}

pub struct MenuLabels {
    pub open: &'static str,
    pub quit: &'static str,
    #[cfg(windows)]
    pub restart: &'static str,
}

impl MenuLabels {
    pub fn new(russian: bool) -> Self {
        if russian {
            Self {
                open: "Открыть Koba PC Manager",
                quit: "Закрыть значок в трее",
                #[cfg(windows)]
                restart: "Перезапустить фоновые компоненты",
            }
        } else {
            Self {
                open: "Open Koba PC Manager",
                quit: "Quit tray",
                #[cfg(windows)]
                restart: "Restart background components",
            }
        }
    }
}
