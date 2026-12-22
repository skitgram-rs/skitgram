//! Android shade bridge: bounded display strings in, validated local actions out.
use super::{
    android_notice_model::{Badge, UserAction},
    history::Reports,
    native_notifications::{self, NativeNotice},
};
use crate::i18n::Language;
use jni::{
    objects::{GlobalRef, JClass, JObject, JString, JValue},
    sys::{jboolean, jint},
    JNIEnv, JavaVM, NativeMethod,
};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex, OnceLock,
    },
};

struct JavaBridge {
    vm: JavaVM,
    // Pin the class, not an Activity which Android may recreate in the same process.
    activity_class: GlobalRef,
}

static JAVA: OnceLock<JavaBridge> = OnceLock::new();
static FOREGROUND: AtomicBool = AtomicBool::new(true);
static CALLBACKS_READY: AtomicBool = AtomicBool::new(false);
#[cfg(not(feature = "history-lab"))]
static SYSTEM_LOCALE_REFRESH_PENDING: AtomicBool = AtomicBool::new(false);

// Bit 0 is enabled; the remaining bits are a process-local preview generation.
static PREVIEWS: AtomicU64 = AtomicU64::new(0);

// The Java receiver handles only capability verification. It posts an intent
// to the same worker that owns notification/account state and TDLib requests.
const MAX_ACTIONS: usize = 32;
struct Slot {
    owner: u64,
    wake: Reports,
    queue: VecDeque<(u32, UserAction)>,
}
static ACTIONS: Mutex<Option<Slot>> = Mutex::new(None);
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

pub(super) struct ActionSession(u64);
impl ActionSession {
    // The JNI calls below only enqueue on Java MAIN, and never call back into
    // this lock. Serialize them with replacement/teardown of the action owner.
    fn with_current(&self, f: impl FnOnce(u64)) {
        if let Ok(slot) = ACTIONS.lock() {
            if slot.as_ref().is_some_and(|s| s.owner == self.0) {
                f(self.0);
            }
        }
    }

    pub fn send_if_current(&self, send: impl FnOnce()) {
        self.with_current(|_| send());
    }

    pub fn clear(&self) {
        self.with_current(|owner| {
            push_preview_state(preview_state());
            update(owner, 2, 0, 0, 0, false, None);
        });
    }

    pub fn publish(&self, notice: NativeNotice, card: u32, preview: u64, badge: Badge) {
        if CALLBACKS_READY.load(Ordering::Acquire) {
            self.with_current(|owner| update(owner, 0, notice.id, card, preview, notice.silent, Some(badge)));
        }
    }

    pub fn remove(&self, ids: &[u32], privacy: bool) {
        if ids.is_empty() {
            return;
        }
        // Never split an oversized transaction into partially visible mutations.
        if ids.len() > MAX_ACTIONS {
            self.clear();
            return;
        }
        self.with_current(|owner| {
            with_java(|env, bridge| {
                let class: &JClass<'_> = bridge.activity_class.as_obj().into();
                let array = env.new_int_array(ids.len() as i32)?;
                let values: Vec<i32> = ids.iter().map(|id| *id as i32).collect();
                env.set_int_array_region(&array, 0, &values)?;
                let array = JObject::from(array);
                env.call_static_method(
                    class,
                    "removeNotices",
                    "(JZ[I)V",
                    &[JValue::Long(owner as i64), JValue::Bool(u8::from(privacy)), JValue::Object(&array)],
                )?;
                Ok(())
            });
        });
    }

    pub fn failed(&self, id: u32, uncertain: bool) {
        self.with_current(|owner| update(owner, if uncertain { 4 } else { 3 }, id, 0, 0, false, None));
    }

    pub fn take(&self) -> VecDeque<(u32, UserAction)> {
        ACTIONS
            .lock()
            .ok()
            .and_then(|mut slot| {
                slot.as_mut()
                    .filter(|s| s.owner == self.0)
                    .map(|s| std::mem::take(&mut s.queue))
            })
            .unwrap_or_default()
    }
}
impl Drop for ActionSession {
    fn drop(&mut self) {
        self.clear();
        if let Ok(mut slot) = ACTIONS.lock() {
            if slot.as_ref().is_some_and(|s| s.owner == self.0) {
                *slot = None;
            }
        }
    }
}
pub(super) fn attach_actions(wake: Reports) -> ActionSession {
    let owner = NEXT_OWNER.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut slot) = ACTIONS.lock() {
        *slot = Some(Slot {
            owner,
            wake,
            queue: VecDeque::new(),
        });
    }
    let session = ActionSession(owner);
    session.clear();
    session
}

extern "system" fn notice_action(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    kind: jint,
    id: jint,
    answer: JString<'_>,
) -> jboolean {
    if id <= 0 || !CALLBACKS_READY.load(Ordering::Acquire) {
        return 0;
    }
    let intent = match kind {
        1 => {
            if answer.is_null() {
                return 0;
            }
            let Ok(value) = env.get_string(&answer) else {
                let _ = env.exception_clear();
                return 0;
            };
            let text = value.to_string_lossy().into_owned();
            if text.trim().is_empty() || text.encode_utf16().count() > 4096 {
                return 0;
            }
            UserAction::Reply(text)
        }
        2 => UserAction::Read,
        _ => return 0,
    };
    let wake = if let Ok(mut slot) = ACTIONS.lock() {
        let Some(slot) = slot.as_mut() else { return 0 };
        if slot.queue.len() >= MAX_ACTIONS {
            return 0;
        }
        slot.queue.push_back((id as u32, intent));
        slot.wake.clone()
    } else {
        return 0;
    };
    wake.waker().wake();
    1
}

pub(super) fn preview_state() -> u64 {
    PREVIEWS.load(Ordering::Acquire)
}
pub(super) fn previews() -> bool {
    preview_state() & 1 != 0
}
pub(crate) fn set_previews(enabled: bool) {
    let mut before = preview_state();
    let state = loop {
        if (before & 1 != 0) == enabled {
            return;
        }
        let Some(next) = (before & !1).checked_add(2) else { return };
        let next = next | u64::from(enabled);
        match PREVIEWS.compare_exchange_weak(before, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break next,
            Err(actual) => before = actual,
        }
    };
    push_preview_state(state);
}
fn push_preview_state(state: u64) {
    with_java(|env, bridge| {
        let class: &JClass<'_> = bridge.activity_class.as_obj().into();
        env.call_static_method(
            class,
            "setNoticePreviews",
            "(J)V",
            &[JValue::Long(state as i64)],
        )?;
        Ok(())
    });
}

/// Send the resolved app language, not the preference ("system" is not a locale).
pub(crate) fn set_app_locale(language: Language) {
    with_java(|env, bridge| {
        let class: &JClass<'_> = bridge.activity_class.as_obj().into();
        let tag = JObject::from(env.new_string(language.tag())?);
        env.call_static_method(
            class,
            "setAppLocale",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&tag)],
        )?;
        Ok(())
    });
}

#[cfg(not(feature = "history-lab"))]
pub(crate) fn android_system_language_tags() -> Option<Vec<String>> {
    with_java(|env, bridge| {
        let class: &JClass<'_> = bridge.activity_class.as_obj().into();
        let value = env
            .call_static_method(class, "systemLocaleTags", "()Ljava/lang/String;", &[])?
            .l()?;
        if value.is_null() {
            return Ok(None);
        }
        let value = JString::from(value);
        let tags: String = env.get_string(&value)?.into();
        let tags: Vec<_> = tags
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect();
        Ok((!tags.is_empty()).then_some(tags))
    })
    .flatten()
}

// Runs on the Slint thread before its session starts. Resolving the class
// from Android's Activity avoids relying on the class loader of a Rust worker.
pub(crate) fn init(app: &slint::android::AndroidApp) {
    if JAVA.get().is_some() {
        return;
    }
    let Ok(vm) = (unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }) else {
        return;
    };
    let class = {
        let Ok(mut env) = vm.attach_current_thread() else {
            return;
        };
        // Android owns the valid global Activity reference for this call.
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let class = env.with_local_frame(4, |env| {
            let class = env.get_object_class(&activity)?;
            // NativeActivity dlopens its DSO using its own loader. Exporting a
            // Java_* symbol alone does not make it discoverable to the VM.
            // Register static methods against this actual Activity class.
            env.register_native_methods(
                &class,
                &[
                    NativeMethod {
                        name: "nativeNetworkChanged".into(),
                        sig: "(I)V".into(),
                        fn_ptr: network_changed as *mut std::ffi::c_void,
                    },
                    NativeMethod {
                        name: "nativeNoticeForeground".into(),
                        sig: "(Z)V".into(),
                        fn_ptr: notice_foreground as *mut std::ffi::c_void,
                    },
                    NativeMethod {
                        name: "nativeNoticePermissionChanged".into(),
                        sig: "(I)V".into(),
                        fn_ptr: notice_permission_changed as *mut std::ffi::c_void,
                    },
                    NativeMethod {
                        name: "nativeNoticeAction".into(),
                        sig: "(IILjava/lang/String;)Z".into(),
                        fn_ptr: notice_action as *mut std::ffi::c_void,
                    },
                ],
            )?;
            env.new_global_ref(class)
        });
        if class.is_err() {
            let _ = env.exception_clear();
        }
        class
    };
    if let Ok(activity_class) = class {
        if JAVA.set(JavaBridge { vm, activity_class }).is_ok() {
            with_java(|env, bridge| {
                let class: &JClass<'_> = bridge.activity_class.as_obj().into();
                env.call_static_method(class, "enableNoticeCallbacks", "()V", &[])?;
                Ok(())
            });
        }
    }
}

fn with_java<T>(
    callback: impl FnOnce(&mut JNIEnv<'_>, &JavaBridge) -> jni::errors::Result<T>,
) -> Option<T> {
    let bridge = JAVA.get()?;
    let mut env = bridge.vm.attach_current_thread().ok()?;
    let result = env.with_local_frame(12, |env| callback(env, bridge));
    if result.is_err() {
        let _ = env.exception_clear();
    }
    result.ok()
}

static NETWORK: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(3);
pub(super) fn network() -> i32 { NETWORK.load(Ordering::Acquire) }
fn wake_worker() {
    if let Some(reports) = ACTIONS.lock().ok().and_then(|slot|slot.as_ref().map(|s|s.wake.clone())) {
        reports.waker().wake();
    }
}
extern "system" fn network_changed(_env: JNIEnv<'_>, _class: JClass<'_>, kind: i32) {
    if NETWORK.swap(kind,Ordering::AcqRel)!=kind {wake_worker();}
}
extern "system" fn notice_foreground(_env: JNIEnv<'_>, _class: JClass<'_>, foreground: jboolean) {
    FOREGROUND.store(foreground != 0, Ordering::Release);
    wake_worker();
    CALLBACKS_READY.store(true, Ordering::Release);
    #[cfg(not(feature = "history-lab"))]
    if foreground != 0 && !SYSTEM_LOCALE_REFRESH_PENDING.swap(true, Ordering::AcqRel) {
        // This runs on Android's looper; do not capture an Activity or GUI handle.
        let posted = slint::invoke_from_event_loop(|| {
            SYSTEM_LOCALE_REFRESH_PENDING.store(false, Ordering::Release);
            if app_in_foreground() {
                crate::preferences::refresh_android_system_language();
            }
        });
        if posted.is_err() {
            SYSTEM_LOCALE_REFRESH_PENDING.store(false, Ordering::Release);
        }
    }
}

pub(crate) fn app_in_foreground() -> bool {
    FOREGROUND.load(Ordering::Acquire)
}

extern "system" fn notice_permission_changed(_env: JNIEnv<'_>, _class: JClass<'_>, status: jint) {
    if (0..=2).contains(&status) {
        native_notifications::permission_changed(status);
    }
}

pub(crate) fn permission_status() -> i32 {
    if !CALLBACKS_READY.load(Ordering::Acquire) {
        return 2;
    }
    with_java(|env, bridge| {
        let class: &JClass<'_> = bridge.activity_class.as_obj().into();
        env.call_static_method(class, "noticePermissionStatus", "()I", &[])?
            .i()
    })
    .unwrap_or(2)
}

fn activity_action(method: &str) {
    if !CALLBACKS_READY.load(Ordering::Acquire) {
        return;
    }
    // These functions are reached only from explicit Slint settings actions.
    // The Rust UI thread has the current Activity pointer, the worker does not.
    let raw = crate::ACTIVITY.get();
    if raw.is_null() {
        return;
    }
    with_java(|env, _| {
        let activity = unsafe { JObject::from_raw(raw.cast()) };
        env.call_method(&activity, method, "()V", &[])?;
        Ok(())
    });
}

pub(crate) fn reply_haptic() {
    activity_action("replyHaptic");
}

pub(crate) fn request_permission() {
    activity_action("requestNoticePermission");
}

pub(crate) fn open_notification_settings() {
    activity_action("openNoticeSettings");
}

fn update(operation_owner: u64, operation: i32, id: u32, card: u32, preview: u64, silent: bool, badge: Option<Badge>) {
    with_java(|env, bridge| {
        let class: &JClass<'_> = bridge.activity_class.as_obj().into();
        let rights = badge.as_ref();
        let (title, author, body) = if let Some(q) = rights {
            (
                JObject::from(env.new_string(&q.title)?),
                JObject::from(env.new_string(&q.author)?),
                JObject::from(env.new_string(&q.body)?),
            )
        } else {
            (JObject::null(), JObject::null(), JObject::null())
        };
        env.call_static_method(
            class,
            "updateNotice",
            "(JIIIJZZZZILjava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Long(operation_owner as i64),
                JValue::Int(operation),
                JValue::Int(id as i32),
                JValue::Int(card as i32),
                JValue::Long(preview as i64),
                JValue::Bool(u8::from(silent)),
                JValue::Bool(u8::from(rights.is_some_and(|q| q.can_reply))),
                JValue::Bool(u8::from(rights.is_some_and(|q| q.can_read))),
                JValue::Bool(u8::from(rights.is_some_and(|q| q.show_preview))),
                JValue::Int(rights.map_or(0, |q| q.attachment)),
                JValue::Object(&title),
                JValue::Object(&author),
                JValue::Object(&body),
            ],
        )?;
        Ok(())
    });
}
