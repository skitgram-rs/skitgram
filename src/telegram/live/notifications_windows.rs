//! Local Windows 10/11 notifications from the running TDLib worker.
//! The Shell identity belongs to the portable launcher, not to an extracted process.
use super::native_notifications::{permission_changed, NoticeAction};
use crate::i18n::windows_shell_labels;
use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    fs,
    io::ErrorKind,
    mem::ManuallyDrop,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicI32, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use windows::{
    core::{Interface, BSTR, GUID, HSTRING, PCWSTR},
    Data::Xml::Dom::{IXmlNode, XmlDocument},
    Win32::{
        Foundation::PROPERTYKEY,
        Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS},
        System::{
            Com::{
                CoCreateInstance, CoTaskMemFree, IPersistFile,
                StructuredStorage::{
                    InitPropVariantFromCLSID, PropVariantToGUID, PROPVARIANT, PROPVARIANT_0,
                    PROPVARIANT_0_0, PROPVARIANT_0_0_0,
                },
                CLSCTX_INPROC_SERVER, STGM_READ,
            },
            Variant::VT_LPWSTR,
            WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
        },
        UI::{
            Shell::{
                FOLDERID_Programs, IShellLinkW, PropertiesSystem::IPropertyStore, SHChangeNotify,
                SHGetKnownFolderPath, SHStrDupW, SetCurrentProcessExplicitAppUserModelID,
                ShellLink, KF_FLAG_DEFAULT, SHCNE_UPDATEITEM, SHCNF_FLUSHNOWAIT, SHCNF_PATHW,
                SLGP_RAWPATH,
            },
            WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible},
        },
    },
    UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
};

#[cfg(feature = "public-client")]
const IDENTITY: (&str, &str, GUID) = (
    "SkitGram.Desktop.Portable",
    "SkitGram (portable).lnk",
    GUID::from_u128(0xe4fdac31_e28b_42c4_88c0_e9515c41fa88),
);
#[cfg(not(feature = "public-client"))]
const IDENTITY: (&str, &str, GUID) = (
    "SkitGram.Desktop.PrivatePortable",
    "SkitGram Private (portable).lnk",
    GUID::from_u128(0xde8fcd17_8495_471e_9368_f3769e79a886),
);
const PORTABLE_PATH_ENV: &str = "SKITGRAM_PORTABLE_PATH";
const SHOW_GROUP: &str = "messages";
const APP_MODEL: GUID = GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3);
const PKEY_APP_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: APP_MODEL,
    pid: 5,
};
const PKEY_STUB_ACTIVATOR: PROPERTYKEY = PROPERTYKEY {
    fmtid: APP_MODEL,
    pid: 26,
};
// Shared first four slots match the common UI contract with Android.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
enum Status {
    Missing = 0,
    Ready = 1,
    Checking = 3,
    NotPortable = 4,
    OldLink = 5,
    Collision = 6,
    DisabledApp = 7,
    DisabledUser = 8,
    DisabledPolicy = 9,
    ApiError = 10,
}

pub(crate) fn app_in_foreground() -> bool {
    let mut pid = 0;
    // SAFETY: HWND is a borrowed OS handle and the out parameter is valid.
    unsafe {
        let window = GetForegroundWindow();
        // The native tray menu can briefly focus our hidden receiver. That
        // does not mean the user is looking at the selected conversation.
        if !IsWindowVisible(window).as_bool() {
            return false;
        }
        GetWindowThreadProcessId(window, Some(&mut pid));
    }
    pid == std::process::id()
}

struct WinApartment;
impl WinApartment {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: only called on a dedicated worker or before desktop setup in CLI mode.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}
impl Drop for WinApartment {
    fn drop(&mut self) {
        // SAFETY: this guard only outlives WinRT objects on its initializing thread.
        unsafe { RoUninitialize() }
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}
fn portable_path() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os(PORTABLE_PATH_ENV)?);
    let this = std::env::current_exe().ok()?;
    // Only the launcher supplies this path; the unpacked executable must never
    // become a durable Shell identity. Lexical equality is sufficient for our
    // own launcher's child (the recorded shortcut is separately canonicalized).
    (p.is_absolute()
        && p.extension().is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        && p != this
        && p.is_file())
    .then_some(p)
}
/// A matching process/shortcut identity is set before any window is created.
pub(crate) fn bind_process_identity() {
    if portable_path().is_some() {
        let id = wide(OsStr::new(IDENTITY.0));
        // SAFETY: null-terminated UTF-16. This changes only our process.
        if let Err(error) = unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(id.as_ptr())) }
        {
            eprintln!("Windows notification identity: {:?}", error.code());
        }
    }
}

fn same_file_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}
fn shortcut_path() -> windows::core::Result<PathBuf> {
    // SAFETY: known-folder API returns a valid COM-allocated, terminated path.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None)?;
        let folder = OsString::from_wide(p.as_wide());
        CoTaskMemFree(Some(p.0.cast()));
        Ok(PathBuf::from(folder).join(IDENTITY.1))
    }
}
fn existing_entry(path: &Path) -> bool {
    // Treat errors other than NotFound as an occupied, non-overwritable path.
    !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound)
}

fn owned_shortcut_at(path: &Path) -> windows::core::Result<Option<PathBuf>> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Ok(None);
    }
    let file = wide(path.as_os_str());
    // SAFETY: WinRT/COM initialized by caller; all UTF-16 buffers are valid.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?
            .Load(PCWSTR(file.as_ptr()), STGM_READ)?;
        let properties: IPropertyStore = link.cast()?;
        let name = BSTR::try_from(&properties.GetValue(&PKEY_APP_ID)?)?;
        let clsid = PropVariantToGUID(&properties.GetValue(&PKEY_STUB_ACTIVATOR)?)?;
        if name != IDENTITY.0 || clsid != IDENTITY.2 {
            return Ok(None);
        }
        let mut args = [0; 2];
        link.GetArguments(&mut args)?;
        if args[0] != 0 {
            return Ok(None);
        }
        let mut target = vec![0; 32_768];
        // Inspect only the stored path; never resolve/launch a shortcut.
        link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
        let Some(end) = target.iter().position(|&n| n == 0).filter(|n| *n > 0) else {
            return Ok(None);
        };
        let target = PathBuf::from(OsString::from_wide(&target[..end]));
        Ok(target.is_absolute().then_some(target))
    }
}
#[derive(Debug, Eq, PartialEq)]
enum Shortcut {
    Missing,
    Current,
    Stale(PathBuf),
    Foreign,
}
fn shortcut_kind(path: &Path, target: &Path) -> Shortcut {
    if !existing_entry(path) {
        return Shortcut::Missing;
    }
    match owned_shortcut_at(path).ok().flatten() {
        Some(value) if same_file_path(&value, target) => Shortcut::Current,
        Some(value) => Shortcut::Stale(value),
        None => Shortcut::Foreign,
    }
}

fn string_property(text: &str) -> windows::core::Result<PROPVARIANT> {
    let text = wide(OsStr::new(text));
    // SAFETY: SHStrDupW allocates with CoTaskMem. PROPVARIANT owns it as VT_LPWSTR
    // and windows-rs calls PropVariantClear at Drop.
    let pwsz = unsafe { SHStrDupW(PCWSTR(text.as_ptr()))? };
    Ok(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_LPWSTR,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 { pwszVal: pwsz },
            }),
        },
    })
}
struct TemporaryLink(PathBuf);
impl Drop for TemporaryLink {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[derive(Debug, Eq, PartialEq)]
enum RegisterError {
    Collision,
    Io,
}
impl RegisterError {
    fn message(self) -> &'static str {
        match self {
            Self::Collision => {
                "A different shortcut uses the SkitGram name. It was not overwritten."
            }
            Self::Io => "Could not update the SkitGram Start menu shortcut.",
        }
    }
}
fn move_unused(from: &Path, to: &Path) -> windows::core::Result<()> {
    let source = wide(from.as_os_str());
    let dest = wide(to.as_os_str());
    // SAFETY: both are terminated UTF-16 paths. Do not replace any existing file.
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(dest.as_ptr()),
            MOVE_FILE_FLAGS(0),
        )
    }
}
fn register(target: &Path, shortcut: &Path) -> Result<(), RegisterError> {
    let previous = match shortcut_kind(shortcut, target) {
        Shortcut::Current => return Ok(()),
        Shortcut::Missing => None,
        Shortcut::Stale(original) => Some(original),
        Shortcut::Foreign => return Err(RegisterError::Collision),
    };
    let parent = shortcut.parent().ok_or(RegisterError::Io)?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_nanos());
    let temp_path = parent.join(format!(".skitgram-{}-{nonce}.tmp", std::process::id()));
    if existing_entry(&temp_path) {
        return Err(RegisterError::Io);
    }
    let temp = TemporaryLink(temp_path);
    let native_target = wide(target.as_os_str());
    let draft = wide(temp.0.as_os_str());
    // SAFETY: the calling thread initialized COM. Strings remain valid.
    let write = || -> windows::core::Result<()> {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(PCWSTR(native_target.as_ptr()))?;
            let props: IPropertyStore = link.cast()?;
            props.SetValue(&PKEY_APP_ID, &string_property(IDENTITY.0)?)?;
            // Stub for notification history, deliberately no COM-server registration.
            props.SetValue(
                &PKEY_STUB_ACTIVATOR,
                &InitPropVariantFromCLSID(&IDENTITY.2)?,
            )?;
            props.Commit()?;
            link.cast::<IPersistFile>()?
                .Save(PCWSTR(draft.as_ptr()), true)
        }
    };
    write().map_err(|error| {
        eprintln!("Windows notification shortcut save: {:?}", error.code());
        RegisterError::Io
    })?;
    if let Some(previous) = previous {
        // Explicit Connect can retarget an old, ours-only shortcut after a
        // new versioned portable replaces it. Move to a fresh backup first
        // and re-check the moved file; never overwrite a racing foreign link.
        let backup = parent.join(format!(".skitgram-{}-{nonce}.backup", std::process::id()));
        if shortcut_kind(shortcut, target) != Shortcut::Stale(previous.clone()) {
            return Err(RegisterError::Collision);
        }
        move_unused(shortcut, &backup).map_err(|_| RegisterError::Io)?;
        if owned_shortcut_at(&backup).ok().flatten().as_ref() != Some(&previous) {
            let _ = move_unused(&backup, shortcut); // on collision preserve the backup
            return Err(RegisterError::Collision);
        }
        if move_unused(&temp.0, shortcut).is_err() {
            let _ = move_unused(&backup, shortcut); // restore the last known good link if possible
            return Err(RegisterError::Io);
        }
        let _ = fs::remove_file(backup); // only the reverified previous SkitGram link
        Ok(())
    } else {
        move_unused(&temp.0, shortcut).map_err(|_| {
            if existing_entry(shortcut) {
                RegisterError::Collision
            } else {
                RegisterError::Io
            }
        })
    }
}
fn refresh_shortcut(shortcut: &Path) {
    let path = wide(shortcut.as_os_str());
    // SAFETY: SHCNF_PATHW specifies a valid UTF-16 path, without any special objects.
    unsafe {
        SHChangeNotify(
            SHCNE_UPDATEITEM,
            SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
            Some(path.as_ptr().cast()),
            None,
        )
    };
}
fn unregister(shortcut: &Path) -> Result<(), &'static str> {
    if !existing_entry(shortcut) {
        return Ok(());
    }
    if owned_shortcut_at(shortcut).ok().flatten().is_none() {
        return Err("The existing Start menu shortcut does not belong to SkitGram.");
    }
    if let Ok(history) = ToastNotificationManager::History() {
        let _ = history.ClearWithId(&HSTRING::from(IDENTITY.0));
    }
    fs::remove_file(shortcut).map_err(|_| "Could not remove the SkitGram Start menu shortcut.")
}
/// Handles only explicit Windows notification commands, before UI and account setup.
pub fn handle_cli() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    let arg = args.next()?;
    let installing = arg == "--register-windows-notifications";
    if !installing && arg != "--unregister-windows-notifications" {
        return None;
    }
    if args.next().is_some() {
        return Some(2);
    }
    let result = (|| {
        let target = portable_path().ok_or("Run this command on the SkitGram portable EXE.")?;
        let _win = WinApartment::new().map_err(|_| "Windows notification API is unavailable.")?;
        let link = shortcut_path().map_err(|_| "Could not find the Start menu Programs folder.")?;
        if installing {
            register(&target, &link).map_err(RegisterError::message)?;
            refresh_shortcut(&link);
            Ok(())
        } else {
            unregister(&link)
        }
    })();
    Some(match result {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("{message}");
            1
        }
    })
}

static STATUS: AtomicI32 = AtomicI32::new(Status::Missing as i32);
static STATUS_STARTED: AtomicBool = AtomicBool::new(false);
static STATUS_BUSY: AtomicBool = AtomicBool::new(false);

fn classify_setting(setting: NotificationSetting) -> Status {
    match setting {
        NotificationSetting::Enabled => Status::Ready,
        NotificationSetting::DisabledForApplication => Status::DisabledApp,
        NotificationSetting::DisabledForUser => Status::DisabledUser,
        NotificationSetting::DisabledByGroupPolicy => Status::DisabledPolicy,
        _ => Status::ApiError,
    }
}
fn check_link(link: &Path, target: &Path) -> Status {
    match shortcut_kind(link, target) {
        Shortcut::Missing => Status::Missing,
        Shortcut::Current => Status::Ready,
        Shortcut::Stale(_) => Status::OldLink,
        Shortcut::Foreign => Status::Collision,
    }
}
fn setting() -> windows::core::Result<NotificationSetting> {
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(IDENTITY.0))?.Setting()
}
fn status_work(install: bool) -> Status {
    let Some(target) = portable_path() else {
        return Status::NotPortable;
    };
    let Ok(_win) = WinApartment::new() else {
        return Status::ApiError;
    };
    let Ok(link) = shortcut_path() else {
        return Status::ApiError;
    };
    if install {
        match register(&target, &link) {
            Ok(()) => refresh_shortcut(&link),
            Err(RegisterError::Collision) => return Status::Collision,
            Err(RegisterError::Io) => return Status::ApiError,
        }
    }
    let registration = check_link(&link, &target);
    if registration != Status::Ready {
        return registration;
    }
    // A just-created link can take a short time to reach the shell index.
    let mut status = setting().map_or(Status::ApiError, classify_setting);
    if install {
        for delay in [160, 440] {
            if status != Status::ApiError {
                break;
            }
            thread::sleep(Duration::from_millis(delay));
            status = setting().map_or(Status::ApiError, classify_setting);
        }
    }
    status
}
fn publish_status(status: Status) {
    let value = status as i32;
    if STATUS.swap(value, Ordering::AcqRel) != value {
        permission_changed(value);
    }
}
fn start_status_work(install: bool) {
    if STATUS_BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    publish_status(Status::Checking);
    if thread::Builder::new()
        .name("skitgram-toast-status".into())
        .spawn(move || {
            let status = status_work(install);
            publish_status(status);
            STATUS_BUSY.store(false, Ordering::Release);
        })
        .is_err()
    {
        publish_status(Status::ApiError);
        STATUS_BUSY.store(false, Ordering::Release);
    }
}
pub(crate) fn permission_status() -> i32 {
    if !STATUS_STARTED.swap(true, Ordering::AcqRel) {
        start_status_work(false);
    }
    STATUS.load(Ordering::Acquire)
}
pub(crate) fn request_permission() {
    STATUS_STARTED.store(true, Ordering::Release);
    start_status_work(true);
}

const QUEUE_LIMIT: usize = 64;
fn push_pending(queue: &mut VecDeque<NoticeAction>, action: NoticeAction) {
    if matches!(&action, NoticeAction::Clear) || queue.len() >= QUEUE_LIMIT {
        queue.clear();
        queue.push_back(NoticeAction::Clear);
        if !matches!(&action, NoticeAction::Publish(_)) {
            return;
        }
    }
    match &action {
        NoticeAction::Publish(new) => queue.retain(|entry| match entry {
            NoticeAction::Publish(old) => old.id != new.id,
            NoticeAction::Remove(id) => *id != new.id,
            NoticeAction::Clear => true,
        }),
        NoticeAction::Remove(id) => queue.retain(|entry| match entry {
            NoticeAction::Publish(old) => old.id != *id,
            NoticeAction::Remove(old) => old != id,
            NoticeAction::Clear => true,
        }),
        NoticeAction::Clear => unreachable!(),
    }
    queue.push_back(action);
}

struct Mailbox {
    queue: Arc<Mutex<VecDeque<NoticeAction>>>,
    wake: mpsc::SyncSender<()>,
}
impl Mailbox {
    fn new() -> Option<Self> {
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let (wake, events) = mpsc::sync_channel(1);
        let pending = Arc::clone(&queue);
        thread::Builder::new()
            .name("skitgram-toast-delivery".into())
            .spawn(move || {
                // Keep the worker alive even after a failed preflight. Each
                // wake drains the bounded queue and retries stale OS state.
                let mut win = WinApartment::new().ok();
                while events.recv().is_ok() {
                    if win.is_none() {
                        win = WinApartment::new().ok();
                    }
                    let registration = if win.is_none() {
                        Status::ApiError
                    } else if let Some(target) = portable_path() {
                        shortcut_path().map_or(Status::ApiError, |link| check_link(&link, &target))
                    } else {
                        Status::NotPortable
                    };
                    loop {
                        let action = pending.lock().ok().and_then(|mut q| q.pop_front());
                        let Some(action) = action else { break };
                        let publishing = matches!(&action, NoticeAction::Publish(_));
                        if registration != Status::Ready {
                            if publishing && !STATUS_BUSY.load(Ordering::Acquire) {
                                publish_status(registration);
                            }
                            continue;
                        }
                        match run_action(action) {
                            Ok(Some(s)) if !STATUS_BUSY.load(Ordering::Acquire) => {
                                publish_status(s)
                            }
                            Err(error) if publishing && !STATUS_BUSY.load(Ordering::Acquire) => {
                                // Log only a failure stage/HRESULT, never chat or text.
                                if STATUS.load(Ordering::Acquire) != Status::ApiError as i32 {
                                    eprintln!("Windows notification delivery: {:?}", error.code());
                                }
                                publish_status(Status::ApiError);
                            }
                            _ => {}
                        }
                    }
                }
            })
            .ok()?;
        Some(Self { queue, wake })
    }
}
/// TDLib thread enqueues bounded intents only. All shell calls run elsewhere.
pub(crate) fn deliver(action: NoticeAction) {
    static MAILBOX: OnceLock<Option<Mailbox>> = OnceLock::new();
    if let Some(mail) = MAILBOX.get_or_init(Mailbox::new) {
        if let Ok(mut q) = mail.queue.lock() {
            push_pending(&mut q, action);
        }
        let _ = mail.wake.try_send(());
    }
}
fn toast_tag(id: u32) -> HSTRING {
    HSTRING::from(format!("{id:08x}"))
}
macro_rules! toast {
    ($audio:literal) => {
        concat!(
            "<toast><visual><binding template=\"ToastGeneric\">",
            "<text>SkitGram</text>",
            "</binding></visual>",
            $audio,
            "</toast>"
        )
    };
}
fn toast_skeleton(silent: bool) -> &'static str {
    if silent {
        toast!("<audio silent=\"true\"/>")
    } else {
        toast!("")
    }
}
/// Builds the generic XML without touching notification delivery or history.
fn toast_document(silent: bool, caption: Option<&str>) -> windows::core::Result<XmlDocument> {
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(toast_skeleton(silent)))?;
    if let Some(caption) = caption.filter(|s| !s.is_empty()) {
        let binding = xml.GetElementsByTagName(&HSTRING::from("binding"))?.Item(0)?;
        let text: IXmlNode = xml.CreateElement(&HSTRING::from("text"))?.cast()?;
        let body: IXmlNode = xml.CreateTextNode(&HSTRING::from(caption))?.cast()?;
        text.AppendChild(&body)?;
        binding.AppendChild(&text)?;
    }
    Ok(xml)
}

fn run_action(action: NoticeAction) -> windows::core::Result<Option<Status>> {
    let app_id = HSTRING::from(IDENTITY.0);
    let group = HSTRING::from(SHOW_GROUP);
    match action {
        NoticeAction::Publish(notice) => {
            let notifier = ToastNotificationManager::CreateToastNotifierWithId(&app_id)?;
            let status = classify_setting(notifier.Setting()?);
            if status != Status::Ready {
                return Ok(Some(status));
            }
            // Normally published before TDLib starts. Without a snapshot,
            // keep the brand-only generic toast, never a message preview.
            let labels = windows_shell_labels();
            let caption = labels.as_ref().map(|copy| copy.new_message.as_str());
            let xml = toast_document(notice.silent, caption)?;
            let toast = ToastNotification::CreateToastNotification(&xml)?;
            toast.SetGroup(&group)?;
            toast.SetTag(&toast_tag(notice.id))?;
            notifier.Show(&toast)?;
            // API acceptance is not evidence that a banner was displayed.
            Ok(Some(Status::Ready))
        }
        NoticeAction::Remove(id) => ToastNotificationManager::History()?
            .RemoveGroupedTagWithId(&toast_tag(id), &group, &app_id)
            .map(|_| None),
        NoticeAction::Clear => ToastNotificationManager::History()?
            .ClearWithId(&app_id)
            .map(|_| None),
    }
}

#[cfg(test)]
mod tests {
    use super::super::native_notifications::NativeNotice;
    use super::*;
    fn publish(id: u32, silent: bool) -> NoticeAction {
        NoticeAction::Publish(NativeNotice { id, silent })
    }
    #[test]
    fn replacement_and_removal_collapse_pending_intents() {
        let mut q = VecDeque::new();
        push_pending(&mut q, publish(22, false));
        push_pending(&mut q, publish(22, true));
        assert_eq!(q.len(), 1);
        assert!(matches!(q.front(), Some(NoticeAction::Publish(n)) if n.silent));
        push_pending(&mut q, NoticeAction::Remove(22));
        assert_eq!(q.len(), 1);
        assert!(matches!(q.front(), Some(NoticeAction::Remove(22))));
        push_pending(&mut q, NoticeAction::Clear);
        assert_eq!(q.len(), 1);
        assert!(matches!(q.front(), Some(NoticeAction::Clear)));
    }
    #[test]
    fn overflow_clears_stale_history_before_next_toast() {
        let mut q = VecDeque::new();
        for id in 0..=QUEUE_LIMIT as u32 {
            push_pending(&mut q, publish(id, false));
        }
        assert_eq!(q.len(), 2);
        assert!(matches!(q.front(), Some(NoticeAction::Clear)));
        assert!(matches!(q.back(), Some(NoticeAction::Publish(n)) if n.id == QUEUE_LIMIT as u32));
    }
    #[test]
    fn creates_and_validates_an_owned_link_without_overwriting_other_files() {
        let Some(scratch) =
            std::env::var_os("SKITGRAM_TEST_WIN_NOTICES_SCRATCH").map(PathBuf::from)
        else {
            // An integration fixture supplies a dedicated, off-shell scratch directory.
            return;
        };
        assert!(scratch.is_dir());
        let target = std::env::current_exe().unwrap();
        let _apartment = WinApartment::new().unwrap();
        let path = scratch.join("fixture-owned.lnk");
        let other = scratch.join("fixture-unrelated.lnk");
        let old = scratch.join("fixture-old-portable.exe");
        assert!(
            !existing_entry(&path),
            "fixture requires new scratch directory"
        );
        assert!(
            !existing_entry(&other),
            "fixture requires new scratch directory"
        );
        fs::write(&other, b"unrelated file").unwrap();
        assert_eq!(check_link(&other, &target), Status::Collision);
        assert_eq!(register(&target, &other), Err(RegisterError::Collision));
        assert_eq!(fs::read(&other).unwrap(), b"unrelated file");
        assert_eq!(check_link(&path, &target), Status::Missing);
        assert!(!existing_entry(&old));
        fs::write(&old, b"old portable, not executed").unwrap();
        register(&old, &path).unwrap();
        assert_eq!(check_link(&path, &old), Status::Ready);
        fs::remove_file(&old).unwrap(); // historical launcher moved away
        assert_eq!(check_link(&path, &target), Status::OldLink);
        register(&target, &path).unwrap();
        assert_eq!(check_link(&path, &target), Status::Ready);
        register(&target, &path).unwrap(); // same owned link is idempotent
        fs::remove_file(&path).unwrap();
        fs::remove_file(&other).unwrap();
    }
    #[test]
    fn normal_foreign_shell_link_is_never_rewritten() {
        let Some(scratch) =
            std::env::var_os("SKITGRAM_TEST_WIN_NOTICES_SCRATCH").map(PathBuf::from)
        else {
            return;
        };
        let target = std::env::current_exe().unwrap();
        let _apartment = WinApartment::new().unwrap();
        let foreign = scratch.join("fixture-valid-foreign.lnk");
        assert!(!existing_entry(&foreign));
        // A genuine .lnk without our AUMID/stub, not merely a malformed file.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(PCWSTR(wide(target.as_os_str()).as_ptr()))
                .unwrap();
            link.cast::<IPersistFile>()
                .unwrap()
                .Save(PCWSTR(wide(foreign.as_os_str()).as_ptr()), true)
                .unwrap();
        }
        let before = fs::read(&foreign).unwrap();
        assert_eq!(check_link(&foreign, &target), Status::Collision);
        assert_eq!(register(&target, &foreign), Err(RegisterError::Collision));
        assert_eq!(fs::read(&foreign).unwrap(), before);
        fs::remove_file(foreign).unwrap();
    }
    #[test]
    fn system_block_reasons_are_not_link_failures() {
        assert_eq!(
            classify_setting(NotificationSetting::Enabled),
            Status::Ready
        );
        assert_eq!(
            classify_setting(NotificationSetting::DisabledForApplication),
            Status::DisabledApp
        );
        assert_eq!(
            classify_setting(NotificationSetting::DisabledForUser),
            Status::DisabledUser
        );
        assert_eq!(
            classify_setting(NotificationSetting::DisabledByGroupPolicy),
            Status::DisabledPolicy
        );
        assert_eq!(
            classify_setting(NotificationSetting::DisabledByManifest),
            Status::ApiError
        );
    }
    #[test]
    fn generic_xml_encodes_app_language_and_falls_back_to_brand_only() {
        use crate::i18n::{Language, LanguagePreference};
        let _apartment = WinApartment::new().unwrap();
        let host_tags = || ["de-DE"];
        let ready = &[Language::German, Language::English];
        let app_locale = LanguagePreference::Explicit(Language::English)
            .resolve_with(host_tags, ready);
        assert_eq!(LanguagePreference::System.resolve_with(host_tags, ready), Language::German);
        assert_eq!(app_locale, Language::English);
        let caption = match app_locale {
            Language::English => "New & <synthetic> message",
            _ => "Andere Nachricht",
        };
        for silent in [false, true] {
            for caption in [Some(caption), None, Some("")] {
                let xml = toast_document(silent, caption).unwrap();
                let text = xml.GetElementsByTagName(&HSTRING::from("text")).unwrap();
                let caption = caption.filter(|s| !s.is_empty());
                assert_eq!(text.Length().unwrap(), if caption.is_some() { 2 } else { 1 });
                assert_eq!(text.Item(0).unwrap().InnerText().unwrap(), "SkitGram");
                let serialized = xml.GetXml().unwrap().to_string_lossy();
                if let Some(caption) = caption {
                    assert_eq!(text.Item(1).unwrap().InnerText().unwrap(), caption);
                    assert!(serialized.contains("&amp;"));
                    assert!(serialized.contains("&lt;synthetic"));
                }
                assert!(!serialized.contains("launch="));
                assert!(!serialized.contains("<actions"));
                assert_eq!(
                    xml.GetElementsByTagName(&HSTRING::from("audio")).unwrap().Length().unwrap(),
                    if silent { 1 } else { 0 },
                );
                if silent {
                    assert!(serialized.contains("silent=\"true\""));
                }
            }
        }
        assert_eq!(SHOW_GROUP, "messages");
        assert_eq!(toast_tag(u32::MAX), "ffffffff");
        #[cfg(feature = "public-client")]
        assert_eq!(IDENTITY.0, "SkitGram.Desktop.Portable");
        #[cfg(not(feature = "public-client"))]
        assert_eq!(IDENTITY.0, "SkitGram.Desktop.PrivatePortable");
    }
}
