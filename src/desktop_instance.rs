//! Windows interactive launch rendezvous; there is no account or command payload.
use std::{
    cell::UnsafeCell,
    ffi::c_void,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    marker::PhantomPinned,
    mem::size_of,
    os::windows::{fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle},
    path::Path,
    ptr::{null, null_mut},
    sync::{Arc, atomic::{AtomicU8, Ordering}},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

type Raw = *mut c_void;
const BAD: Raw = -1isize as Raw;
const SHARE_READ: u32 = 1; // owner denies concurrent writers and FILE_SHARE_DELETE
const SHARE_READ_WRITE: u32 = 3; // contender is read-only and permits the owner
const OPEN_REPARSE: u32 = 0x0020_0000;
const A_REPARSE: u32 = 0x400;
const OVERLAPPED: u32 = 0x4000_0000;
const PIPE_FIRST: u32 = 0x0008_0000;
const PIPE_DUPLEX: u32 = 3;
const PIPE_LOCAL_MESSAGE: u32 = 4 | 2 | 8; // TYPE_MESSAGE | READMODE_MESSAGE | REJECT_REMOTE
const PIPE_SQOS_IDENTIFY: u32 = 0x0010_0000 | 0x0001_0000;
const ENDPOINT_MISSING: i32 = 2;
const SHARING_VIOLATION: i32 = 32;
const PIPE_BUSY: i32 = 231;
const PIPE_NO_DATA: i32 = 232;
const PIPE_CONNECTED: i32 = 535;
const IO_PENDING: i32 = 997;
const WAIT_OBJECT: u32 = 0;
const WAIT_TIMEOUT: u32 = 258;
const INFINITE: u32 = u32::MAX;
const STARTUP: Duration = Duration::from_secs(4);
const CLIENT_IO: u32 = 350;
const GUI_OUTCOME_MS: u32 = 850;
const CLIENT_OUTCOME_MS: u32 = 1200;
const SHOW: u8 = 0x53;
const RESTORED: u8 = 0x41;
const DECLINED: u8 = 0x44;
const RECEIVED: u8 = 0x52;
const LEASE_MAGIC: [u8; 4] = *b"SKG1";

#[repr(C)]
struct Security {
    length: u32,
    descriptor: Raw,
    inherit: i32,
}
#[repr(C)]
struct FileId {
    volume: u64,
    id: [u8; 16],
}
#[repr(C)]
#[derive(Default)]
struct FileStandard {
    allocated: i64,
    length: i64,
    links: u32,
    delete_pending: u8,
    directory: u8,
}
#[repr(C)]
#[derive(Default)]
struct FileTime { low: u32, high: u32 }
#[repr(C)]
struct Ov {
    internal: usize,
    high: usize,
    offset: [u32; 2],
    event: Raw,
}

#[link(name = "kernel32")]
extern "system" {
    fn CloseHandle(h: Raw) -> i32;
    fn LocalFree(h: Raw) -> Raw;
    fn GetCurrentProcess() -> Raw;
    fn GetCurrentProcessId() -> u32;
    fn ProcessIdToSessionId(pid: u32, out: *mut u32) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Raw;
    fn GetProcessTimes(h: Raw, creation: *mut FileTime, exit: *mut FileTime,
                       kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn GetFileInformationByHandleEx(h: Raw, class: i32, out: Raw, len: u32) -> i32;
    fn CreateNamedPipeW(name: *const u16, open: u32, mode: u32, instances: u32, out: u32,
                        input: u32, timeout: u32, security: *const Security) -> Raw;
    fn ConnectNamedPipe(h: Raw, ov: *mut Ov) -> i32;
    fn DisconnectNamedPipe(h: Raw) -> i32;
    fn GetNamedPipeServerProcessId(h: Raw, out: *mut u32) -> i32;
    fn GetNamedPipeServerSessionId(h: Raw, out: *mut u32) -> i32;
    fn GetNamedPipeClientSessionId(h: Raw, out: *mut u32) -> i32;
    fn SetNamedPipeHandleState(h: Raw, mode: *const u32, max: *const u32, timeout: *const u32) -> i32;
    fn CreateFileW(name: *const u16, access: u32, share: u32, sec: *const Security,
                   creation: u32, flags: u32, template: Raw) -> Raw;
    fn CreateEventW(sec: *const Security, manual: i32, initial: i32, name: *const u16) -> Raw;
    fn ResetEvent(h: Raw) -> i32;
    fn SetEvent(h: Raw) -> i32;
    fn WaitForMultipleObjects(count: u32, handles: *const Raw, all: i32, millis: u32) -> u32;
    fn ReadFile(h: Raw, buf: *mut u8, count: u32, out: *mut u32, ov: *mut Ov) -> i32;
    fn WriteFile(h: Raw, buf: *const u8, count: u32, out: *mut u32, ov: *mut Ov) -> i32;
    // The pinned SDK uses LPOVERLAPPED in both declarations.
    fn CancelIoEx(h: Raw, ov: *mut Ov) -> i32;
    fn GetOverlappedResult(h: Raw, ov: *mut Ov, count: *mut u32, wait: i32) -> i32;
}
#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(h: Raw, access: u32, token: *mut Raw) -> i32;
    fn GetTokenInformation(token: Raw, class: i32, out: Raw, size: u32, used: *mut u32) -> i32;
    fn ConvertSidToStringSidW(sid: Raw, text: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text: *const u16, rev: u32,
                                                            out: *mut Raw, size: *mut u32) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn AllowSetForegroundWindow(pid: u32) -> i32;
}

struct Handle(Raw);
// Owned, non-inheritable kernel handles, which Windows allows other threads to wait/signal.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Handle {
    fn new(raw: Raw) -> io::Result<Self> {
        if raw.is_null() || raw == BAD { Err(io::Error::last_os_error()) } else { Ok(Self(raw)) }
    }
}
impl Drop for Handle {
    fn drop(&mut self) { unsafe { CloseHandle(self.0); } }
}
struct LocalAllocation(Raw);
impl Drop for LocalAllocation {
    fn drop(&mut self) { unsafe { LocalFree(self.0); } }
}

fn yes(ok: i32) -> io::Result<()> {
    if ok != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn reject(detail: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, detail)
}

fn sid(process: Raw) -> io::Result<String> {
    // All buffers below are passed to documented Win32 output parameters. TOKEN_USER
    // starts with its SID pointer; aligned storage and its API-provided length stay live.
    unsafe {
        let mut token = null_mut();
        yes(OpenProcessToken(process, 8, &mut token))?; // TOKEN_QUERY
        let token = Handle::new(token)?;
        let mut bytes = 0;
        GetTokenInformation(token.0, 1, null_mut(), 0, &mut bytes); // TokenUser
        if !(16..=4096).contains(&bytes) { return Err(reject("unsupported user token")); }
        let mut buffer = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
        yes(GetTokenInformation(token.0, 1, buffer.as_mut_ptr().cast(), bytes, &mut bytes))?;
        let mut p: *mut u16 = null_mut();
        yes(ConvertSidToStringSidW(buffer[0] as Raw, &mut p))?;
        let _owned = LocalAllocation(p.cast());
        for len in 0..192 {
            if *p.add(len) == 0 {
                let s = String::from_utf16(std::slice::from_raw_parts(p, len))
                    .map_err(|_| reject("invalid user SID"))?;
                if !s.starts_with("S-1-") || !s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'S' | b'-')) {
                    return Err(reject("invalid user SID"));
                }
                return Ok(s);
            }
        }
        Err(reject("user SID too long"))
    }
}
fn session(pid: u32) -> io::Result<u32> {
    let mut id = 0;
    yes(unsafe { ProcessIdToSessionId(pid, &mut id) })?;
    Ok(id)
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Occupant { pid: u32, created: u64 }
impl Occupant {
    fn live(pid: u32, process: Raw) -> io::Result<Self> {
        let (mut birth, mut exit, mut kernel, mut user) = (
            FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
        yes(unsafe { GetProcessTimes(process, &mut birth, &mut exit, &mut kernel, &mut user) })?;
        let created = u64::from(birth.low) | (u64::from(birth.high) << 32);
        if pid == 0 || created == 0 { return Err(reject("unsupported SkitGram owner identity")); }
        Ok(Self { pid, created })
    }
    fn publish(self, file: &mut File) -> io::Result<()> {
        let mut bytes = [0; 16];
        bytes[..4].copy_from_slice(&LEASE_MAGIC);
        bytes[4..8].copy_from_slice(&self.pid.to_le_bytes());
        bytes[8..].copy_from_slice(&self.created.to_le_bytes());
        file.seek(SeekFrom::Start(0))?;
        // The acquired writer already verified length zero or exactly this record.
        // Overwrite only the protocol record, never truncate unknown contents.
        file.write_all(&bytes)
    }
    fn read(file: &File) -> io::Result<Option<Self>> {
        let mut bytes = Vec::with_capacity(17);
        file.take(17).read_to_end(&mut bytes)?;
        if bytes.len() != 16 || bytes[..4] != LEASE_MAGIC { return Ok(None); }
        let pid = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        let created = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        Ok((pid != 0 && created != 0).then_some(Self { pid, created }))
    }
}

fn endpoint(file: &File, user: &str) -> io::Result<Vec<u16>> {
    let mut key = FileId { volume: 0, id: [0; 16] };
    yes(unsafe {
        GetFileInformationByHandleEx(file.as_raw_handle(), 18, (&mut key as *mut FileId).cast(),
                                     size_of::<FileId>() as u32)
    })?; // FileIdInfo, shared across genuine NTFS directory/path aliases
    if key.id == [0; 16] { return Err(reject("unavailable lease file identity")); }
    let id = u128::from_le_bytes(key.id);
    Ok(wide(&format!(r"\\.\pipe\SkitGram.Activate.v1.{user}.{:016x}.{id:032x}", key.volume)))
}
fn server(name: &[u16], user: &str) -> io::Result<Handle> {
    // Protected DACL with only this user in the allow-list, not WD or anonymous.
    let sddl = wide(&format!("D:P(A;;GA;;;{user})"));
    let mut sd = null_mut();
    yes(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut sd, null_mut())
    })?;
    let descriptor = LocalAllocation(sd);
    let access = Security { length: size_of::<Security>() as u32, descriptor: descriptor.0, inherit: 0 };
    Handle::new(unsafe {
        CreateNamedPipeW(name.as_ptr(), PIPE_DUPLEX | PIPE_FIRST | OVERLAPPED, PIPE_LOCAL_MESSAGE,
                         1, 16, 16, CLIENT_IO, &access)
    })
}
fn event() -> io::Result<Handle> {
    Handle::new(unsafe { CreateEventW(null(), 1, 0, null()) })
}

// Kernel-mutated state stays at one pinned address; no Rust reference aliases
// its OVERLAPPED or buffer during I/O. Only this routine can submit or join it.
struct PendingIo {
    ov: UnsafeCell<Ov>,
    byte: UnsafeCell<u8>,
    _pin: PhantomPinned,
}
enum PipeIo { Connect, Read, Write(u8) }

/// A request never returns while the kernel may still access its storage.
fn overlapped(h: &Handle, completed: &Handle, stop: Option<&Handle>, millis: u32,
              operation: PipeIo) -> io::Result<(u32, u8)> {
    yes(unsafe { ResetEvent(completed.0) })?;
    let first = match &operation { PipeIo::Write(b) => *b, _ => 0 };
    let pinned = Box::pin(PendingIo {
        ov: UnsafeCell::new(Ov { internal: 0, high: 0, offset: [0; 2], event: completed.0 }),
        byte: UnsafeCell::new(first),
        _pin: PhantomPinned,
    });
    let op = pinned.as_ref().get_ref();
    let ov = op.ov.get();
    let byte = op.byte.get();
    // With non-null OVERLAPPED, ReadFile and WriteFile get NULL count pointers.
    // We ask GetOverlappedResult for the count on *both* success paths.
    let issued = unsafe { match operation {
        PipeIo::Connect => ConnectNamedPipe(h.0, ov),
        PipeIo::Read => ReadFile(h.0, byte, 1, null_mut(), ov),
        PipeIo::Write(_) => WriteFile(h.0, byte.cast_const(), 1, null_mut(), ov),
    }};
    if issued == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(IO_PENDING) { return Err(error); }
        let handles = [completed.0, stop.map_or(null_mut(), |s| s.0)];
        let wait = unsafe { WaitForMultipleObjects(if stop.is_some() { 2 } else { 1 }, handles.as_ptr(), 0, millis) };
        if wait != WAIT_OBJECT {
            let error = if wait == WAIT_TIMEOUT { io::Error::from(io::ErrorKind::TimedOut) }
                else if wait == WAIT_OBJECT + 1 { io::Error::from(io::ErrorKind::Interrupted) }
                else { io::Error::last_os_error() };
            // CancelIoEx can race with normal completion (ERROR_NOT_FOUND).
            // Always join completion with the same live handle and pointer before returning.
            let mut ignored = 0;
            unsafe {
                CancelIoEx(h.0, ov);
                GetOverlappedResult(h.0, ov, &mut ignored, 1);
            }
            return Err(error);
        }
    }
    let mut count = 0;
    yes(unsafe { GetOverlappedResult(h.0, ov, &mut count, 1) })?;
    Ok((count, unsafe { *byte }))
}
fn stopped(stop: &Handle) -> bool {
    unsafe { WaitForMultipleObjects(1, &stop.0, 0, 0) != WAIT_TIMEOUT }
}
fn read_byte(h: &Handle, done: &Handle, stop: Option<&Handle>, millis: u32) -> io::Result<u8> {
    let (n, byte) = overlapped(h, done, stop, millis, PipeIo::Read)?;
    // Message mode returns ERROR_MORE_DATA on an oversized message; never accept its first byte.
    if n == 1 { Ok(byte) } else { Err(io::Error::from(io::ErrorKind::InvalidData)) }
}
fn write_byte(h: &Handle, done: &Handle, stop: Option<&Handle>, millis: u32, byte: u8) -> io::Result<()> {
    let (n, _) = overlapped(h, done, stop, millis, PipeIo::Write(byte))?;
    if n == 1 { Ok(()) } else { Err(io::Error::from(io::ErrorKind::WriteZero)) }
}

const AWAITING: u8 = 0;
const IN_GUI: u8 = 1;
const SHOWN: u8 = 2;
const NOT_SHOWN: u8 = 3;
const CANCELED: u8 = 4;

struct Outcome { status: AtomicU8, done: Handle }
impl Outcome {
    fn new() -> io::Result<Arc<Self>> {
        Ok(Arc::new(Self { status: AtomicU8::new(AWAITING), done: event()? }))
    }

    fn cancel(&self) {
        let _ = self.status.compare_exchange(AWAITING, CANCELED, Ordering::AcqRel, Ordering::Acquire);
    }

    fn await_gui(&self, stop: &Handle) -> bool {
        // Stop is first so teardown wins when both events are signalled.
        let handles = [stop.0, self.done.0];
        let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, GUI_OUTCOME_MS) };
        if wait != WAIT_OBJECT + 1 {
            self.cancel();
            return false;
        }
        self.status.load(Ordering::Acquire) == SHOWN
    }
}

/// One queued GUI attempt, not an acknowledgement. Late callbacks that never
/// started when the worker timed out/stopped cannot raise a window afterward.
pub(crate) struct RestoreRequest(Arc<Outcome>);
impl RestoreRequest {
    pub(crate) fn complete(self, show: impl FnOnce() -> bool) {
        let reply = self.0;
        if reply.status.compare_exchange(AWAITING, IN_GUI, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return;
        }
        let seen = show();
        reply.status.store(if seen { SHOWN } else { NOT_SHOWN }, Ordering::Release);
        unsafe { SetEvent(reply.done.0); }
    }
}

fn budget(until: Instant, cap: u32) -> io::Result<u32> {
    let ms = until.saturating_duration_since(Instant::now()).as_millis().min(u128::from(cap)) as u32;
    if ms == 0 { Err(io::Error::from(io::ErrorKind::TimedOut)) } else { Ok(ms) }
}

fn qualify(h: &Handle, user: &str, this_session: u32) -> io::Result<(Occupant, Handle)> {
    let (mut owner, mut owner_session) = (0, 0);
    yes(unsafe { GetNamedPipeServerProcessId(h.0, &mut owner) })?;
    yes(unsafe { GetNamedPipeServerSessionId(h.0, &mut owner_session) })?;
    if owner == 0 || owner_session != this_session {
        return Err(reject("SkitGram instance belongs to another Windows session"));
    }
    let process = match Handle::new(unsafe { OpenProcess(0x1000, 0, owner) }) {
        Ok(p) => p, // QUERY_LIMITED_INFORMATION
        Err(e) if e.raw_os_error() == Some(87) => return Err(io::Error::from(io::ErrorKind::NotFound)),
        Err(e) => return Err(e),
    };
    if sid(process.0)? != user { return Err(reject("SkitGram instance belongs to another Windows user")); }
    Ok((Occupant::live(owner, process.0)?, process))
}

fn peer_gone(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::NotFound) ||
        matches!(e.raw_os_error(), Some(109 | 232 | 233))
}

fn forward(name: &[u16], user: &str, this_session: u32, expected: Occupant, until: Instant,
           grant_focus: &impl Fn(u32)) -> io::Result<bool> {
    let pipe = match Handle::new(unsafe {
        CreateFileW(name.as_ptr(), 0xc000_0000, 0, null(), 3, OVERLAPPED | PIPE_SQOS_IDENTIFY, null_mut())
    }) {
        Ok(p) => p,
        Err(e) if matches!(e.raw_os_error(), Some(ENDPOINT_MISSING | PIPE_BUSY)) => return Ok(false),
        Err(e) => return Err(e),
    };
    let (owner, _identity_lifetime) = match qualify(&pipe, user, this_session) {
        Ok(v) => v,
        Err(e) if peer_gone(&e) => return Ok(false),
        Err(e) => return Err(e),
    };
    if owner != expected { return Ok(false); } // startup record raced, or this is not its server
    if let Err(e) = yes(unsafe { SetNamedPipeHandleState(pipe.0, &2, null(), null()) }) {
        if peer_gone(&e) { return Ok(false); }
        return Err(e);
    } // READMODE_MESSAGE
    // Eligibility is the OS's decision; never grant foreground to any other PID.
    grant_focus(owner.pid);
    let done = event()?;
    let outcome = budget(until, CLIENT_IO).and_then(|ms| write_byte(&pipe, &done, None, ms, SHOW))
        .and_then(|_| budget(until, CLIENT_OUTCOME_MS))
        .and_then(|ms| read_byte(&pipe, &done, None, ms));
    match outcome {
        Ok(shown @ (RESTORED | DECLINED)) => {
            // Confirm receipt so its writer does not disconnect and discard our reply.
            let _ = budget(until, CLIENT_IO).and_then(|ms| write_byte(&pipe, &done, None, ms, RECEIVED));
            Ok(shown == RESTORED)
        }
        Ok(_) => Err(reject("unexpected SkitGram activation response")),
        Err(e) if peer_gone(&e) => Ok(false),
        Err(e) => Err(e),
    }
}

pub(crate) enum Launch {
    Primary(Lease),
    Restored,
}
pub(crate) struct Lease {
    // Drop an unbound startup endpoint first, then release the writer.
    pipe: Option<Handle>,
    origin_session: u32,
    _file: File,
}

fn regular(file: &File) -> io::Result<()> {
    let props = file.metadata()?;
    if !props.is_file() || props.file_attributes() & A_REPARSE != 0 {
        return Err(reject("SkitGram lease is not a regular file"));
    }
    let mut standard = FileStandard::default();
    yes(unsafe {
        GetFileInformationByHandleEx(file.as_raw_handle(), 1, (&mut standard as *mut FileStandard).cast(),
                                     size_of::<FileStandard>() as u32)
    })?; // FileStandardInfo: reject aliases that could point at an unrelated file.
    if standard.links != 1 || standard.delete_pending != 0 || standard.directory != 0 {
        return Err(reject("SkitGram lease is not a single-link regular file"));
    }
    Ok(())
}

fn writer(path: &Path) -> io::Result<(File, bool)> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).share_mode(SHARE_READ).custom_flags(OPEN_REPARSE);
    match options.clone().create_new(true).open(path) {
        Ok(file) => Ok((file, true)),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => options.open(path).map(|file| (file, false)),
        Err(e) => Err(e),
    }
}

fn accept_existing_contents(file: &File) -> io::Result<()> {
    match file.metadata()?.len() {
        0 => Ok(()), // a prior process may have crashed between create and publish
        16 if Occupant::read(file)?.is_some() => Ok(()),
        _ => Err(reject("unknown SkitGram lease contents")),
    }
}

pub(crate) fn claim(database: &Path) -> io::Result<Launch> {
    claim_with(database, |pid| unsafe { AllowSetForegroundWindow(pid); })
}

fn claim_with(database: &Path, grant_focus: impl Fn(u32)) -> io::Result<Launch> {
    // Dedicated state only: no TDLib file, profile or key is opened here. The OS
    // releases the write lease on normal shutdown and on process termination.
    let until = Instant::now() + STARTUP;
    fs::create_dir_all(database)?;
    let path = database.join(".skitgram-instance-v1");
    let own_process = unsafe { GetCurrentProcess() };
    let pid = unsafe { GetCurrentProcessId() };
    let user = sid(own_process)?;
    let here = session(pid)?;
    loop {
        if Instant::now() >= until { return Err(io::Error::from(io::ErrorKind::WouldBlock)); }
        match writer(&path) {
            Ok((mut file, created)) => {
                regular(&file)?;
                if !created { accept_existing_contents(&file)?; }
                let name = endpoint(&file, &user)?;
                let pipe = server(&name, &user)?;
                if Instant::now() >= until { return Err(io::Error::from(io::ErrorKind::WouldBlock)); }
                Occupant::live(pid, own_process)?.publish(&mut file)?;
                return Ok(Launch::Primary(Lease { pipe: Some(pipe), origin_session: here, _file: file }));
            }
            Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) || e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        // A held lease rules out the worker path, regardless of unavailable/slow IPC.
        if Instant::now() >= until { return Err(io::Error::from(io::ErrorKind::WouldBlock)); }
        match OpenOptions::new().read(true).share_mode(SHARE_READ_WRITE)
            .custom_flags(OPEN_REPARSE).open(&path) {
            Ok(file) => {
                regular(&file)?;
                if let Some(known) = Occupant::read(&file)? {
                    let name = endpoint(&file, &user)?;
                    if Instant::now() >= until { return Err(io::Error::from(io::ErrorKind::WouldBlock)); }
                    if forward(&name, &user, here, known, until, &grant_focus)? { return Ok(Launch::Restored); }
                }
            }
            Err(e) if matches!(e.raw_os_error(), Some(ENDPOINT_MISSING | SHARING_VIOLATION)) => {},
            Err(e) => return Err(e),
        }
        let left = until.saturating_duration_since(Instant::now());
        if !left.is_zero() { thread::sleep(left.min(Duration::from_millis(32))); }
    }
}

pub(crate) struct Listener {
    stop: Arc<Handle>,
    worker: Option<JoinHandle<()>>,
}
impl Lease {
    pub(crate) fn listen(&mut self, dispatch: impl Fn(RestoreRequest) -> bool + Send + 'static) -> io::Result<Listener> {
        let pipe = self.pipe.take().ok_or_else(|| reject("activation listener already bound"))?;
        let done = event()?;
        let stop = Arc::new(event()?);
        let running = stop.clone();
        let origin_session = self.origin_session;
        let worker = thread::Builder::new().name("skitgram-activate".into()).spawn(move || {
            while !stopped(&running) {
                let connected = overlapped(&pipe, &done, Some(&running), INFINITE, PipeIo::Connect);
                if let Err(e) = connected {
                    match e.raw_os_error() {
                        Some(PIPE_CONNECTED) => {} // a client connected before ConnectNamedPipe
                        Some(PIPE_NO_DATA) => {
                            unsafe { DisconnectNamedPipe(pipe.0); }
                            continue; // a client connected and closed before the accept
                        }
                        _ => break, // No hot spin on invalid/closed handle.
                    }
                }
                let mut peer_session = 0;
                let local_desktop = unsafe { GetNamedPipeClientSessionId(pipe.0, &mut peer_session) } != 0
                    && peer_session == origin_session;
                if local_desktop && !stopped(&running) {
                    if let Ok(SHOW) = read_byte(&pipe, &done, Some(&running), CLIENT_IO) {
                        if !stopped(&running) {
                            if let Ok(reply) = Outcome::new() {
                                let queued = dispatch(RestoreRequest(reply.clone()));
                                let restored = if queued { reply.await_gui(&running) } else {
                                    reply.cancel();
                                    false
                                };
                                let byte = if restored { RESTORED } else { DECLINED };
                                if !stopped(&running) && write_byte(&pipe, &done, Some(&running), CLIENT_IO, byte).is_ok() {
                                    let _ = read_byte(&pipe, &done, Some(&running), CLIENT_IO);
                                }
                            }
                        }
                    }
                }
                unsafe { DisconnectNamedPipe(pipe.0); }
            }
        })?;
        Ok(Listener { stop, worker: Some(worker) })
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        unsafe { SetEvent(self.stop.0); }
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}
