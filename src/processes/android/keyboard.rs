//! Android owns the input method and window. Rust only accepts explicit actions.
#![allow(unsafe_code)]
use super::{
    bridge::{Request, post},
    pad::Sizes,
};
use jni::{
    JNIEnv,
    objects::{JObject, JString},
    sys::{jboolean, jint},
};
use phone_protocol::Command;

/// Corresponds to RemotePanel.handle on the Java main thread.
#[derive(Clone, Copy)]
#[repr(i32)]
pub(super) enum WindowAction {
    Keyboard = 1,
    Power = 3,
    Rotate = 4,
    Full = 5,
    Restore = 6,
    Denied = 8,
    Busy = 9,
    Reset = 10,
    HideKeyboard = 11,
    ClosePower = 12,
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kobaproduction_remote_RemotePanel_submit(
    mut env: JNIEnv,
    _object: JObject,
    action: jint,
    text: JString,
) -> jboolean {
    let cmd = match action {
        0 => {
            let Ok(value) = env.get_string(&text) else {
                return 0;
            };
            Command::Text(String::from(value))
        }
        1 => Command::Backspace,
        2 => Command::Enter,
        3 => Command::Sleep,
        4 => Command::Shutdown,
        5 => return u8::from(post(Request::LeaveFullscreen)),
        _ => return 0,
    };
    u8::from(cmd.allowed(false) && post(Request::Key(cmd)))
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kobaproduction_remote_RemotePanel_sizes(
    _env: JNIEnv,
    _object: JObject,
    height: jint,
    rail: jint,
) {
    let _ = post(Request::Sizes(Sizes::new(height, rail)));
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kobaproduction_remote_RemotePanel_insets(
    env: JNIEnv,
    _object: JObject,
    values: jni::objects::JIntArray,
) {
    let mut edges = [0; 4];
    if env.get_int_array_region(values, 0, &mut edges).is_ok() {
        let _ = post(Request::Insets(edges));
    }
}
