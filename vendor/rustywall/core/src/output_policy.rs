use crate::policy::{APP_RULE, FOCUSED_APP, FULLSCREEN, SAVER};
use crate::settings::BehaviorSettings;

#[derive(Debug, Clone, Copy, Default)]
pub struct PolicyObservation {
    pub fullscreen: bool,
    pub focused: bool,
    pub conserving: bool,
    pub app_rule: bool,
    /// Today's OLED on-time limit has been reached for this output's settings.
    pub oled_limit: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OutputPolicyDecision {
    pub local: u32,
    pub release: bool,
}

/// Each source controls only its own bit; global/session/coverage leases are
/// merged by admission. Keep never authorizes clearing another source.
pub fn output_policy(
    behavior: &BehaviorSettings,
    observed: &PolicyObservation,
) -> OutputPolicyDecision {
    let mut result = OutputPolicyDecision::default();
    if observed.fullscreen && behavior.fullscreen != "keep" {
        result.local |= FULLSCREEN;
    }
    if observed.focused && behavior.focus == "pause" {
        result.local |= FOCUSED_APP;
    }
    if observed.conserving && behavior.power == "pause" {
        result.local |= SAVER;
    }
    if observed.app_rule {
        result.local |= APP_RULE;
    }
    if observed.oled_limit && behavior.oled_limit_minutes > 0 {
        result.local |= crate::policy::OLED_LIMIT;
    }
    result.release = observed.fullscreen && behavior.fullscreen == "release";
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_rule_sets_app_rule_gate_independently_of_fullscreen() {
        let behavior = BehaviorSettings::default();
        let obs = PolicyObservation {
            app_rule: true,
            ..Default::default()
        };
        let dec = output_policy(&behavior, &obs);
        assert_eq!(dec.local & APP_RULE, APP_RULE);
        assert!(!dec.release);
    }

    #[test]
    fn oled_limit_gates_only_when_a_limit_is_set() {
        let mut behavior = BehaviorSettings::default();
        let obs = PolicyObservation {
            oled_limit: true,
            ..Default::default()
        };
        assert_eq!(output_policy(&behavior, &obs).local, 0);
        behavior.oled_limit_minutes = 120;
        assert_eq!(
            output_policy(&behavior, &obs).local & crate::policy::OLED_LIMIT,
            crate::policy::OLED_LIMIT
        );
        let off = PolicyObservation::default();
        assert_eq!(output_policy(&behavior, &off).local, 0);
    }
}
