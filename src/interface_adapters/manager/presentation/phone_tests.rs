use super::*;

const IP: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 42);

#[test]
fn phone_opens_in_nearby_mode_without_a_code() {
    let mut panel = Panel::default();
    panel.reconcile(&[IP]);
    assert!(panel.idle_nearby());
    assert!(panel.qr.is_none());
    panel.select(PhoneMethod::Code);
    panel.update_event(PhoneEvent::Listening("1234567890".into()));
    assert!(panel.qr.is_some());
    panel.update_event(PhoneEvent::Expired);
    assert!(panel.idle_nearby());
    assert!(panel.qr.is_none());
}

#[test]
fn network_refresh_keeps_pending_approval_and_permissions() {
    let mut panel = Panel::default();
    panel.reconcile(&[IP]);
    panel.options.grants.power = true;
    panel.update_event(PhoneEvent::Approval("Phone".into(), 1234));
    panel.reconcile(&[IP]);
    assert!(matches!(panel.event, Some(PhoneEvent::Approval(_, 1234))));
    panel.update_event(PhoneEvent::Saved);
    assert!(panel.idle_nearby());
    assert!(panel.options.grants.power);
    panel.leave();
    assert!(panel.visibility == Visibility::Starting);
    assert_eq!(panel.options.grants, PhoneGrants::default());
}

#[test]
fn network_refresh_keeps_exhausted_attempts_locked() {
    let mut panel = Panel::default();
    panel.reconcile(&[IP]);
    panel.update_event(PhoneEvent::TooManyAttempts);
    panel.reconcile(&[IP]);
    assert!(panel.paused);
    assert!(!panel.idle_nearby());
}

#[test]
fn closing_the_request_on_android_resumes_discovery() {
    let mut panel = Panel::default();
    panel.reconcile(&[IP]);
    panel.update_event(PhoneEvent::Approval("Phone".into(), 42));
    panel.update_event(PhoneEvent::Expired);
    assert!(panel.idle_nearby());
}
