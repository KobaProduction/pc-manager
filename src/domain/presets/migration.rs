use super::{Button, Catalog, Preset, STARTER_POWER_ID};

pub const STARTER_VERSION: u8 = 3;

impl Catalog {
    #[must_use]
    pub fn needs_starter_migration(&self, version: u64) -> bool {
        version < u64::from(STARTER_VERSION)
            && (self.performance || self.energy_saver || !self.power_schemes.is_empty())
    }

    pub fn migrate_presets(&self, version: u64, presets: &mut Vec<Preset>) {
        if !self.needs_starter_migration(version) {
            return;
        }
        if version < 2 {
            for preset in &mut *presets {
                migrate_starter(preset);
            }
        }
        if should_add_starter(version, presets) {
            let starter = self.starter();
            if starter
                .buttons
                .iter()
                .any(|button| !button.actions.is_empty())
            {
                presets.insert(0, starter);
            }
        }
    }
}

fn should_add_starter(version: u64, presets: &[Preset]) -> bool {
    let legacy = presets.iter().any(|preset| preset.id == "starter-energy");
    (version == 0 || legacy)
        && presets.len() < 16
        && !presets.iter().any(|preset| preset.id == STARTER_POWER_ID)
}

fn migrate_starter(preset: &mut Preset) {
    if preset.id != "starter-energy" {
        return;
    }
    preset.visible = false;
    if preset.title == "Energy" && preset.default_title == 0 {
        preset.title = "Power".into();
        preset.default_title = 1;
    }
    for button in &mut preset.buttons {
        migrate_button(button);
    }
}
fn migrate_button(button: &mut Button) {
    if button.default_title != 0 {
        return;
    }
    match (button.id.as_str(), button.title.as_str()) {
        ("starter-min", "Min") => {
            button.title = "Economy".into();
            button.default_title = 2;
        }
        ("starter-max", "Max") => {
            button.title = "Performance".into();
            button.default_title = 3;
        }
        _ => {}
    }
}

#[test]
fn migration_preserves_user_titles_and_does_not_duplicate_the_starter() {
    let catalog = Catalog {
        performance: true,
        ..Default::default()
    };
    let mut legacy = catalog.starter();
    legacy.id = "starter-energy".into();
    legacy.title = "Custom".into();
    let mut presets = vec![legacy];
    catalog.migrate_presets(1, &mut presets);
    catalog.migrate_presets(1, &mut presets);
    assert_eq!(presets.len(), 2);
    assert_eq!(presets[0].id, STARTER_POWER_ID);
    assert!(!presets[1].visible);
    assert_eq!(presets[1].title, "Custom");
}
#[test]
fn migration_does_not_restore_intentionally_removed_presets() {
    let catalog = Catalog {
        energy_saver: true,
        ..Default::default()
    };
    let mut presets = Vec::new();
    catalog.migrate_presets(2, &mut presets);
    assert!(presets.is_empty());
    assert!(!Catalog::default().needs_starter_migration(0));
}
