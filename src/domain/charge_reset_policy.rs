use crate::{BatteryTelemetry, ChargeLimit, Observation};

#[must_use]
pub fn charging_above_protection_limit(telemetry: &BatteryTelemetry) -> bool {
    telemetry.online == Some(true)
        && telemetry.charging == Some(true)
        && telemetry
            .percent
            .is_some_and(|percent| (80..=100).contains(&percent))
        && telemetry
            .rate_w
            .is_some_and(|rate| rate.is_finite() && rate > 0.0)
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChargeMaintenance {
    NoAction,
    RestoreLimit,
    RearmProtection,
}
#[must_use]
pub fn maintenance_decision(
    desired: ChargeLimit,
    observed: ChargeLimit,
    charging_over_limit: bool,
) -> ChargeMaintenance {
    if observed != desired {
        ChargeMaintenance::RestoreLimit
    } else if desired == ChargeLimit::Protection80 && charging_over_limit {
        ChargeMaintenance::RearmProtection
    } else {
        ChargeMaintenance::NoAction
    }
}
#[cfg(test)]
mod maintenance_tests {
    use super::*;
    #[test]
    fn drift_takes_precedence_over_rearm() {
        assert_eq!(
            maintenance_decision(ChargeLimit::Protection80, ChargeLimit::Full, true),
            ChargeMaintenance::RestoreLimit
        );
    }
    #[test]
    fn rearm_only_when_protection_is_selected() {
        assert_eq!(
            maintenance_decision(ChargeLimit::Protection80, ChargeLimit::Protection80, true),
            ChargeMaintenance::RearmProtection
        );
        assert_eq!(
            maintenance_decision(ChargeLimit::Full, ChargeLimit::Full, true),
            ChargeMaintenance::NoAction
        );
        assert_eq!(
            maintenance_decision(ChargeLimit::Protection80, ChargeLimit::Protection80, false),
            ChargeMaintenance::NoAction
        );
    }
}
#[must_use]
pub fn requires_full_charge_reset(charge_limit: Observation<ChargeLimit>) -> bool {
    !matches!(
        charge_limit,
        Observation::NotImplemented | Observation::Unsupported | Observation::Unverified
    )
}

#[cfg(test)]
mod battery_tests {
    use super::{BatteryTelemetry, charging_above_protection_limit};
    fn eligible_battery() -> BatteryTelemetry {
        BatteryTelemetry {
            online: Some(true),
            charging: Some(true),
            discharging: None,
            percent: Some(80),
            remaining_wh: None,
            full_wh: None,
            design_wh: None,
            voltage: None,
            rate_w: Some(1.0),
        }
    }

    #[test]
    fn rearm_requires_positive_charging_at_or_above_eighty_percent() {
        let eligible = eligible_battery();
        assert!(charging_above_protection_limit(&eligible));

        let mut sample = eligible.clone();
        sample.online = Some(false);
        assert!(!charging_above_protection_limit(&sample));
        sample = eligible.clone();
        sample.charging = None;
        assert!(!charging_above_protection_limit(&sample));
        sample = eligible;
        sample.percent = Some(79);
        assert!(!charging_above_protection_limit(&sample));
    }

    #[test]
    fn zero_or_invalid_power_cannot_rearm_charge_protection() {
        for rate in [0.0, f64::NAN] {
            let sample = BatteryTelemetry {
                rate_w: Some(rate),
                ..eligible_battery()
            };
            assert!(!charging_above_protection_limit(&sample));
        }
    }
}
