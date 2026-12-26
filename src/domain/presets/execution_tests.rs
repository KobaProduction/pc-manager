use super::*;
const BALANCED: &str = "{381b4222-f694-41f0-9685-ff5bb260df2e}";
const HIGH: &str = "{8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c}";

fn catalog() -> Catalog {
    Catalog {
        performance: true,
        energy_saver: true,
        brightness: true,
        refresh_rates: vec![60, 120, 165],
        power_schemes: vec![
            (BALANCED.into(), "Balanced".into()),
            (HIGH.into(), "High".into()),
        ],
    }
}

#[test]
fn active_profile_requires_every_observed_action_to_match() {
    let catalog = catalog();
    let presets = [catalog.starter()];
    let mut observed = balanced_controls();
    let active = |state: &ObservedPresetControls| {
        state
            .active_presets(&catalog, &presets)
            .remove(STARTER_POWER_ID)
    };
    assert_eq!(active(&observed).as_deref(), Some("balanced"));
    observed.energy_saver = None;
    assert!(active(&observed).is_none());
    observed.energy_saver = Some(true);
    assert!(active(&observed).is_none());
    observed.performance = Some(PerformanceProfile::Quiet);
    assert_eq!(active(&observed).as_deref(), Some("economy"));
}

#[test]
fn new_power_presets_keep_display_settings_and_select_only_enumerated_schemes() {
    let catalog = catalog();
    let preset = catalog.starter();
    assert!(preset.visible && valid(std::slice::from_ref(&preset)));
    for (button, (profile, scheme, saver)) in preset.buttons.iter().zip([
        (PerformanceProfile::Quiet, BALANCED, true),
        (PerformanceProfile::Balanced, BALANCED, false),
        (PerformanceProfile::Performance, HIGH, false),
    ]) {
        assert_eq!(
            catalog.plan(button).unwrap(),
            [
                Control::Firmware(FirmwareCommand::Performance(profile)),
                Control::PowerScheme(scheme.into()),
                Control::EnergySaver(saver),
            ]
        );
    }
}

#[test]
fn maximum_uses_only_an_unambiguous_named_fallback() {
    let mut single_scheme = catalog();
    single_scheme.power_schemes.truncate(1);
    let starter = single_scheme.starter();
    let actions = &starter.buttons[2].actions;
    assert!(!actions.iter().any(|action| action.kind == 2));
    let custom = "{4dab3c80-52be-4c7a-89b7-533faebc3660}";
    single_scheme
        .power_schemes
        .push((custom.into(), "Максимум".into()));
    let starter = single_scheme.starter();
    assert!(starter.buttons[2].actions.contains(&Action::new(2, custom)));
    single_scheme
        .power_schemes
        .push((BALANCED.into(), "Maximum".into()));
    let starter = single_scheme.starter();
    let actions = &starter.buttons[2].actions;
    assert!(!actions.iter().any(|action| action.kind == 2));
}

fn display_button() -> Button {
    Button {
        id: "economy".into(),
        title: "Economy".into(),
        icon: "quiet".into(),
        default_title: 0,
        actions: vec![Action::new(1, 60), Action::new(4, 45)],
    }
}
#[test]
fn preflight_preserves_order_and_rejects_partial_or_empty_execution() {
    let catalog = Catalog {
        refresh_rates: vec![60, 120],
        brightness: true,
        ..Default::default()
    };
    let mut button = display_button();
    assert_eq!(
        catalog.plan(&button),
        Some(vec![
            Control::DisplayRefresh(RefreshRate::new(60).unwrap()),
            Control::Brightness(Percent::new(45).unwrap()),
        ])
    );
    button.actions.push(Action::new(1, 165));
    assert_eq!(catalog.plan(&button), None);
    button.actions.clear();
    assert_eq!(catalog.plan(&button), None);
}

#[test]
fn all_offered_actions_are_executable_and_ordered() {
    let catalog = catalog();
    let actions = catalog.available_actions();
    let kinds: Vec<_> = actions.iter().map(|action| action.kind).collect();
    assert_eq!(kinds, [0, 0, 0, 1, 1, 1, 2, 2, 3, 3, 4]);
    assert!(
        actions
            .iter()
            .all(|action| catalog.allows(&action.control().unwrap()))
    );
    assert!(Catalog::default().available_actions().is_empty());
}
fn balanced_controls() -> ObservedPresetControls {
    ObservedPresetControls {
        performance: Some(PerformanceProfile::Balanced),
        power_scheme: Some(BALANCED.to_ascii_uppercase()),
        energy_saver: Some(false),
        ..Default::default()
    }
}
