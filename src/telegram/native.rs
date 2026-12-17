//! Single consumer of TDLib's process-wide JSON queue.
use libloading::Library;
use serde_json::Value;
use std::{
    ffi::{c_char, CStr},
    sync::Mutex,
    time::{Duration, Instant},
};
#[cfg(feature = "private-client")]
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};

type Create = unsafe extern "C" fn() -> i32;
type SendJson = unsafe extern "C" fn(i32, *const c_char);
type Receive = unsafe extern "C" fn(f64) -> *const c_char;
type Execute = unsafe extern "C" fn(*const c_char) -> *const c_char;

struct Api {
    create: Create,
    send: SendJson,
    receive: Receive,
    execute: Execute,
}

impl Api {
    fn load() -> Result<Self, &'static str> {
        #[cfg(target_os = "android")]
        let path = "libtdjson.so";
        #[cfg(not(target_os = "android"))]
        let path = std::env::current_exe()
            .map_err(|_| "Executable path unavailable")?
            .with_file_name(if cfg!(windows) {
                "tdjson.dll"
            } else if cfg!(target_os = "macos") {
                "libtdjson.dylib"
            } else {
                "libtdjson.so"
            });
        // SAFETY: shipped td_json_client.h ABI. Keep the module resident because
        // TDLib may still own native threads after the last close update.
        unsafe {
            let lib = Box::leak(Box::new(
                Library::new(path).map_err(|_| "TDLib unavailable")?,
            ));
            Ok(Self {
                create: *lib
                    .get(b"td_create_client_id")
                    .map_err(|_| "Missing create")?,
                send: *lib.get(b"td_send").map_err(|_| "Missing send")?,
                receive: *lib.get(b"td_receive").map_err(|_| "Missing receive")?,
                execute: *lib.get(b"td_execute").map_err(|_| "Missing execute")?,
            })
        }
    }

    fn wait<T>(&self, id: i32, decode: impl Fn(&Value) -> Option<T>) -> Result<T, &'static str> {
        let until = Instant::now() + Duration::from_secs(8);
        while Instant::now() < until {
            // SAFETY: exclusive queue reader. Parse into owned data before
            // another receive/execute invalidates the borrowed C string.
            let ptr = unsafe { (self.receive)(0.2) };
            if ptr.is_null() {
                continue;
            }
            let raw = unsafe { CStr::from_ptr(ptr) };
            let event: Value =
                serde_json::from_slice(raw.to_bytes()).map_err(|_| "Invalid TDLib response")?;
            if event["@client_id"] == id {
                if let Some(result) = decode(&event) {
                    return Ok(result);
                }
            }
        }
        Err("TDLib timeout")
    }
}

fn version(v: &Value) -> Option<String> {
    if v["@extra"] == "probe" && v["@type"] == "optionValueString" {
        return v["value"].as_str().map(str::to_owned);
    }
    None
}

static READER: Mutex<()> = Mutex::new(());
static API: std::sync::OnceLock<Result<Api, &'static str>> = std::sync::OnceLock::new();

/// Blocking. Run on a worker, never on the Slint thread.
pub fn check() -> Result<String, &'static str> {
    let _guard = READER.lock().map_err(|_| "TDLib worker failed")?;
    let api = API.get_or_init(Api::load).as_ref().map_err(|e| *e)?;
    // SAFETY: static nul-terminated requests, client ID allocated by this API.
    let id = unsafe {
        (api.execute)(cr#"{"@type":"setLogVerbosityLevel","new_verbosity_level":0}"#.as_ptr());
        let id = (api.create)();
        (api.send)(
            id,
            cr#"{"@type":"getOption","name":"version","@extra":"probe"}"#.as_ptr(),
        );
        id
    };
    let result = api.wait(id, version);
    // SAFETY: close the same client even on timeout or a malformed response.
    unsafe { (api.send)(id, cr#"{"@type":"close"}"#.as_ptr()) }
    api.wait(id, |v| {
        (v["@type"] == "updateAuthorizationState"
            && v["authorization_state"]["@type"] == "authorizationStateClosed")
            .then_some(())
    })?;
    result
}

#[test]
fn ignores_unrelated_options() {
    let mut event = serde_json::json!({"@type":"optionValueString","value":"1.8.61"});
    assert_eq!(version(&event), None);
    event["@extra"] = "probe".into();
    assert_eq!(version(&event).as_deref(), Some("1.8.61"));
}

#[cfg(feature = "private-client")]
pub(super) struct Client {
    _reader: std::sync::MutexGuard<'static, ()>,
    api: &'static Api,
    id: i32,
    closed: bool,
}

#[cfg(feature = "private-client")]
impl Client {
    pub fn open() -> Result<Self, &'static str> {
        let guard = READER.lock().map_err(|_| "Worker failed")?;
        let api = API.get_or_init(Api::load).as_ref().map_err(|e| *e)?;
        // SAFETY: the module is resident and the JSON literal is NUL terminated.
        let id = unsafe {
            (api.execute)(cr#"{"@type":"setLogVerbosityLevel","new_verbosity_level":0}"#.as_ptr());
            (api.create)()
        };
        let client = Self {
            _reader: guard,
            api,
            id,
            closed: false,
        };
        client.send(serde_json::json!({"@type":"getAuthorizationState"}));
        Ok(client)
    }
    pub fn send(&self, request: Value) {
        if self.closed {
            return;
        }
        let data = std::ffi::CString::new(request.to_string()).expect("JSON escapes NUL");
        // SAFETY: td_send consumes the string before returning.
        unsafe { (self.api.send)(self.id, data.as_ptr()) }
    }
    pub fn next(&mut self, timeout: f64) -> Option<Value> {
        if self.closed {
            return None;
        }
        // SAFETY: guard ensures exclusive access. Copy before next receive.
        let ptr = unsafe { (self.api.receive)(timeout) };
        if ptr.is_null() {
            return None;
        }
        let event: Value =
            serde_json::from_slice(unsafe { CStr::from_ptr(ptr) }.to_bytes()).ok()?;
        if event["@client_id"] != self.id {
            return None;
        }
        self.closed = event["authorization_state"]["@type"] == "authorizationStateClosed";
        Some(event)
    }
    /// Lets `waker` interrupt this client's blocking `next` from any thread.
    /// The returned guard detaches it again, before the client is closed.
    pub fn attach<'a>(&self, waker: &'a Waker) -> Attached<'a> {
        waker.id.store(self.id, SeqCst);
        Attached(waker)
    }
    pub fn close(&mut self) -> bool {
        self.send(serde_json::json!({"@type":"close"}));
        let end = Instant::now() + Duration::from_secs(8);
        while !self.closed && Instant::now() < end {
            self.next(0.1);
        }
        self.closed
    }
}
/// Reply to a wake request. Carries no data and must be skipped by the reader.
#[cfg(feature = "private-client")]
pub(super) fn is_wake(event: &Value) -> bool {
    event["@extra"] == "wake"
}

/// Wakes the single TDLib reader when work arrives from another thread.
/// `td_receive` cannot be interrupted, so the waker sends a cheap local request
/// whose reply returns it at once. At most one wake is in flight: producers
/// skip the request while one is armed and the reader disarms it before it
/// drains every producer. This only replaces polling, never network requests.
#[cfg(feature = "private-client")]
#[derive(Default)]
pub(super) struct Waker {
    id: AtomicI32,
    armed: AtomicBool,
}
#[cfg(feature = "private-client")]
impl Waker {
    /// Callable from any thread, after the work it announces is published.
    pub fn wake(&self) {
        if self.armed.swap(true, SeqCst) {
            return;
        }
        let id = self.id.load(SeqCst);
        if id == 0 {
            // No reader yet: it disarms and drains everything when it starts.
            return;
        }
        if let Some(Ok(api)) = API.get() {
            // SAFETY: td_send is thread safe and copies the static request.
            unsafe { (api.send)(id, cr#"{"@type":"getOption","name":"version","@extra":"wake"}"#.as_ptr()) }
        }
    }
    /// Reader only: call before checking the producers.
    pub fn disarm(&self) {
        self.armed.store(false, SeqCst);
    }
}
#[cfg(feature = "private-client")]
pub(super) struct Attached<'a>(&'a Waker);
#[cfg(feature = "private-client")]
impl Drop for Attached<'_> {
    fn drop(&mut self) {
        self.0.id.store(0, SeqCst);
    }
}
#[cfg(feature = "private-client")]
impl Drop for Client {
    fn drop(&mut self) {
        if !self.closed {
            self.close();
        }
    }
}
