//! Only the activity owns Android views. Rust owns the live WebRTC link.
#![allow(unsafe_code)]
use super::pairing;
use android_activity::AndroidApp;
use egui::Context;
use jni::{
    JNIEnv, JavaVM,
    objects::{JByteArray, JObject, JString, JValue},
    sys::{jboolean, jint, jstring},
};
use std::{
    mem::ManuallyDrop,
    net::Ipv4Addr,
    sync::{Mutex, mpsc},
};

pub(super) enum Request {
    Connect(Ipv4Addr, String),
    Disconnect,
    Language(bool),
    Key(phone_protocol::Command),
    Sizes(super::pad::Sizes),
    LeaveFullscreen,
    Insets([i32; 4]),
}
struct Mailbox {
    sender: mpsc::SyncSender<Request>,
    context: Context,
}
static UI: Mutex<Option<Mailbox>> = Mutex::new(None);
pub(super) struct Bridge {
    app: AndroidApp,
    events: mpsc::Receiver<Request>,
}
impl Bridge {
    pub fn new(app: AndroidApp, ctx: &Context) -> Self {
        let (sender, events) = mpsc::sync_channel(32);
        *UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Mailbox {
            sender,
            context: ctx.clone(),
        });
        let bridge = Self { app, events };
        bridge.status(0);
        bridge
    }
    pub fn next(&self) -> Option<Request> {
        self.events.try_recv().ok()
    }
    pub fn window(&self, action: super::keyboard::WindowAction) {
        self.notify("remoteUi", action as i32);
    }
    pub fn status(&self, status: i32) {
        self.notify("linkStatus", status);
    }
    fn notify(&self, method: &'static str, status: i32) {
        let app = self.app.clone();
        self.app.run_on_java_main_thread(Box::new(move || {
            let _ = notify(&app, method, status);
        }));
    }
}
fn notify(app: &AndroidApp, method: &str, status: i32) -> jni::errors::Result<()> {
    // SAFETY: pointers belong to the live NativeActivity on its main thread.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast())? };
    let mut env = vm.get_env()?;
    let activity = ManuallyDrop::new(unsafe { JObject::from_raw(app.activity_as_ptr().cast()) });
    if env
        .call_method(&*activity, method, "(I)V", &[JValue::Int(status)])
        .is_err()
    {
        env.exception_clear()?;
    }
    Ok(())
}
pub(super) fn post(request: Request) -> bool {
    let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(ui) = ui.as_ref() else { return false };
    if ui.sender.try_send(request).is_err() {
        return false;
    }
    ui.context.request_repaint();
    true
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kobaproduction_remote_MainActivity_control(
    _env: JNIEnv,
    _object: JObject,
    action: jint,
) {
    let _ = post(if action == 0 {
        Request::Disconnect
    } else {
        Request::Language(action == 2)
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kobaproduction_remote_MainActivity_pair(
    mut env: JNIEnv,
    _object: JObject,
    address: JString,
    secret: JString,
    password: jboolean,
) -> jboolean {
    let (Ok(address), Ok(key)) = (env.get_string(&address), env.get_string(&secret)) else {
        return 0;
    };
    let Some((ip, pin)) =
        pairing::credential(&String::from(address), &String::from(key), password != 0)
    else {
        return 0;
    };
    u8::from(post(Request::Connect(ip, pin)))
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kobaproduction_remote_Scanner_decode(
    env: JNIEnv,
    _object: JObject,
    frame: JByteArray,
    width: jint,
    height: jint,
) -> jstring {
    let Ok(data) = env.convert_byte_array(frame) else {
        return std::ptr::null_mut();
    };
    let result = usize::try_from(width)
        .ok()
        .zip(usize::try_from(height).ok())
        .and_then(|(w, h)| pairing::scan(w, h, &data));
    result
        .and_then(|payload| env.new_string(payload).ok())
        .map_or(std::ptr::null_mut(), JString::into_raw)
}
