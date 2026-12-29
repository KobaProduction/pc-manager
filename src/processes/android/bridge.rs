//! Only the activity owns Android views. Rust owns the live WebRTC link.
#![allow(unsafe_code)]
use super::{connection::Login, pairing};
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
    Connect(i32, Ipv4Addr, Login),
    Disconnect(i32),
    Confirm(i32, u32),
    Stored(i32),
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
    pub attempt: i32,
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
        let bridge = Self {
            app,
            events,
            attempt: 0,
        };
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
    pub fn remember(&self, ticket: phone_protocol::Ticket) {
        let app = self.app.clone();
        let attempt = self.attempt;
        self.app.run_on_java_main_thread(Box::new(move || {
            if save_ticket(&app, attempt, &ticket).is_err() {
                let _ = notify(&app, attempt, "saveFailed", 0);
            }
        }));
    }
    fn notify(&self, method: &'static str, status: i32) {
        let app = self.app.clone();
        let attempt = self.attempt;
        self.app.run_on_java_main_thread(Box::new(move || {
            let _ = notify(&app, attempt, method, status);
        }));
    }
}
fn save_ticket(
    app: &AndroidApp,
    attempt: i32,
    ticket: &phone_protocol::Ticket,
) -> jni::errors::Result<()> {
    // All Java references are scoped to this NativeActivity callback.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast())? };
    let mut env = vm.get_env()?;
    let activity = ManuallyDrop::new(unsafe { JObject::from_raw(app.activity_as_ptr().cast()) });
    let args = [&ticket.computer, &ticket.name, &ticket.id, &ticket.key];
    let strings = args.map(|value| env.new_string(value));
    let [computer, name, id, key] = strings;
    let values = [computer?, name?, id?, key?];
    let mut params = vec![JValue::Int(attempt)];
    params.extend(values.iter().map(|value| JValue::Object(value.as_ref())));
    env.call_method(
        &*activity,
        "rememberDevice",
        "(ILjava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
        &params,
    )?;
    Ok(())
}
fn notify(app: &AndroidApp, attempt: i32, method: &str, status: i32) -> jni::errors::Result<()> {
    // SAFETY: pointers belong to the live NativeActivity on its main thread.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast())? };
    let mut env = vm.get_env()?;
    let activity = ManuallyDrop::new(unsafe { JObject::from_raw(app.activity_as_ptr().cast()) });
    if env
        .call_method(
            &*activity,
            method,
            "(II)V",
            &[JValue::Int(attempt), JValue::Int(status)],
        )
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
    id: jint,
) {
    let _ = post(if action == 0 {
        Request::Disconnect(id)
    } else {
        Request::Language(action == 2)
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kobaproduction_remote_MainActivity_confirm(
    _env: JNIEnv,
    _object: JObject,
    number: jint,
    id: jint,
) -> jboolean {
    u8::from(u32::try_from(number).is_ok_and(|value| post(Request::Confirm(id, value))))
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kobaproduction_remote_MainActivity_stored(
    _env: JNIEnv,
    _object: JObject,
    id: jint,
) -> jboolean {
    u8::from(post(Request::Stored(id)))
}

fn attempt(env: &mut JNIEnv, activity: &JObject) -> jni::errors::Result<i32> {
    env.get_field(activity, "attempt", "I")?.i()
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kobaproduction_remote_MainActivity_pair(
    mut env: JNIEnv,
    activity: JObject,
    address: JString,
    secret: JString,
    password: jboolean,
) -> jboolean {
    let Ok(id) = attempt(&mut env, &activity) else {
        return 0;
    };
    let (Ok(address), Ok(key)) = (env.get_string(&address), env.get_string(&secret)) else {
        return 0;
    };
    let Some((ip, pin)) =
        pairing::credential(&String::from(address), &String::from(key), password != 0)
    else {
        return 0;
    };
    let name = phone_model(&mut env).unwrap_or_else(|| "Android".into());
    u8::from(post(Request::Connect(id, ip, Login::Invite(pin, name))))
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

fn phone_model(env: &mut JNIEnv) -> Option<String> {
    let value = env
        .get_static_field("android/os/Build", "MODEL", "Ljava/lang/String;")
        .ok()?
        .l()
        .ok()?;
    let name = String::from(env.get_string(&JString::from(value)).ok()?);
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(32)
        .collect();
    (!name.is_empty()).then_some(name)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_kobaproduction_remote_MainActivity_resumeDevice(
    mut env: JNIEnv,
    activity: JObject,
    address: JString,
    id: JString,
    key: JString,
) -> jboolean {
    let Ok(generation) = attempt(&mut env, &activity) else {
        return 0;
    };
    let (Ok(address), Ok(id), Ok(key)) = (
        env.get_string(&address),
        env.get_string(&id),
        env.get_string(&key),
    ) else {
        return 0;
    };
    let (id, key) = (String::from(id), String::from(key));
    u8::from(restore(generation, &String::from(address), id, key))
}
fn restore(generation: i32, address: &str, id: String, key: String) -> bool {
    let Some(ip) = address
        .parse::<Ipv4Addr>()
        .ok()
        .filter(Ipv4Addr::is_private)
    else {
        return false;
    };
    if !phone_protocol::valid_id(&id)
        || key.len() != 64
        || !key.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return false;
    }
    post(Request::Connect(generation, ip, Login::Saved(id, key)))
}
