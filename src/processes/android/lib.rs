//! Koba PC Manager for Android. All controls use logical touch coordinates.
#[cfg(target_os = "android")]
mod bridge;
#[cfg(any(test, target_os = "android"))]
mod commands;
#[cfg(any(test, target_os = "android"))]
mod connection;
#[cfg(target_os = "android")]
mod controls;
#[cfg(target_os = "android")]
mod display;
#[cfg(target_os = "android")]
mod icons;
#[cfg(target_os = "android")]
mod keyboard;
#[cfg(target_os = "android")]
mod mobile;
#[cfg(any(test, target_os = "android"))]
mod pad;
#[cfg(any(test, target_os = "android"))]
mod pairing;
#[cfg(any(test, target_os = "android"))]
mod viewport;
#[cfg(any(test, target_os = "android"))]
mod volume;

#[cfg(any(test, target_os = "android"))]
#[derive(Clone, Copy)]
struct Language(bool);
#[cfg(any(test, target_os = "android"))]
include!(concat!(env!("OUT_DIR"), "/strings.rs"));

#[cfg(target_os = "android")]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
// android-activity imports this exact symbol with the Rust ABI.
extern "Rust" fn android_main(app: android_activity::AndroidApp) {
    let options = eframe::NativeOptions {
        android_app: Some(app.clone()),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    if let Err(error) = eframe::run_native(
        "Koba PC Manager",
        options,
        Box::new(move |cc| Ok(Box::new(mobile::Mobile::new(app, &cc.egui_ctx)))),
    ) {
        eprintln!("Android renderer: {error}");
    }
}

use egui::{Pos2, Rect};
use phone_protocol::Command;

/// Map only the image area, never the letterbox margins.
#[must_use]
pub fn tap(image: Rect, point: Pos2) -> Option<Command> {
    if !image.is_positive() || !image.contains(point) {
        return None;
    }
    Some(Command::Tap(
        axis(point.x - image.left(), image.width()),
        axis(point.y - image.top(), image.height()),
    ))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn axis(distance: f32, span: f32) -> u16 {
    (distance / span * f32::from(u16::MAX)).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_controls_send_nothing() {
        for language in [Language(true), Language(false)] {
            egui::__run_test_ui(|ui| {
                assert!(pad::Pad::default().show(ui, language).is_none());
            });
        }
    }
    #[test]
    fn tap_is_relative_to_the_actual_image() {
        let area = Rect::from_min_max(egui::pos2(5., 30.), egui::pos2(305., 180.));
        assert_eq!(tap(area, egui::pos2(55., 20.)), None);
        assert_eq!(tap(area, area.center()), Some(Command::Tap(32768, 32768)));
        assert_eq!(
            tap(area, area.right_bottom()),
            Some(Command::Tap(u16::MAX, u16::MAX))
        );
    }
}
