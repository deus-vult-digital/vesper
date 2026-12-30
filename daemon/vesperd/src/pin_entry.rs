//! Reads the Parent PIN from the keyboard while the PIN box on a child's screen is open.
//!
//! The child's tray asks for it when the box opens and stays connected while it is open. It hears how many digits
//! there are and whether the PIN was right. The keyboard goes back to the desktop when the box closes, on Escape or a
//! letter unless the PIN is known to have only digits, after a while without a key, when the desktop leaves the screen, and when vesperd ends.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Take};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc::{self, UnboundedSender};
use vesper_common::auth::PeerIdentity;
use vesper_common::protocol::{ErrorCode, PinEntryState, Response, ResponseData};

use crate::idle_lock::Places;
use crate::server::write_json_line;
use crate::state::DaemonState;

/// How long the keyboard is kept without a key, and at most. Tests don't wait that long.
const IDLE: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(30) };
const LONGEST: Duration = if cfg!(test) { Duration::from_millis(4000) } else { Duration::from_secs(120) };
/// How long the desktop has the keyboard before it can be taken again.
const PAUSE: Duration = Duration::from_secs(3);
/// How long keys at a dark screen only wake it, once for each box. After that they count, in case it stays dark, only
/// seems to be, or a program keeps turning it off.
const WAKING: Duration = if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(3) };
/// After a digit that only woke the screen, a wait this long before a key means that someone types the PIN anew.
const ANEW: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(1) };
/// How long to wait until no key is down.
const ALL_UP: Duration = Duration::from_secs(3);
const MAX_DIGITS: usize = 32;
/// Longer than any answer a tray sends.
const MAX_LINE: usize = 32;

/// What the kernel does with a keyboard. Tests use their own.
pub trait Keyboards: Send + Sync {
    /// Sends its keys to this handle only, until it closes or lets go.
    fn grab(&self, keyboard: &File, on: bool) -> io::Result<()>;
    fn any_key_down(&self, keyboard: &File) -> io::Result<bool>;
    fn show_console(&self, number: u32) -> io::Result<()>;
}

pub struct Kernel;

const EVIOCGRAB: libc::c_ulong = 0x4004_4590;
const EVIOCGKEY_96: libc::c_ulong = 0x8060_4518;
const VT_ACTIVATE: libc::c_ulong = 0x5606;

fn done(result: libc::c_int) -> io::Result<()> {
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

impl Keyboards for Kernel {
    fn grab(&self, keyboard: &File, on: bool) -> io::Result<()> {
        // SAFETY: EVIOCGRAB takes a number and touches no memory.
        done(unsafe { libc::ioctl(keyboard.as_raw_fd(), EVIOCGRAB as _, libc::c_long::from(on)) })
    }

    fn any_key_down(&self, keyboard: &File) -> io::Result<bool> {
        let mut down = [0u8; 96];
        // SAFETY: the request names the size of `down`, and the kernel writes at most that much.
        done(unsafe { libc::ioctl(keyboard.as_raw_fd(), EVIOCGKEY_96 as _, down.as_mut_ptr()) })?;
        Ok(down.iter().any(|b| *b != 0))
    }

    fn show_console(&self, number: u32) -> io::Result<()> {
        let screen = File::open("/dev/tty0")?;
        // SAFETY: VT_ACTIVATE takes a number and touches no memory.
        done(unsafe { libc::ioctl(screen.as_raw_fd(), VT_ACTIVATE as _, libc::c_ulong::from(number)) })
    }
}

/// Whether logind says this user's session is the one on the screen.
pub fn session_active(id: &str, uid: u32) -> bool {
    let Ok(shown) = Command::new("loginctl").args(["show-session", id, "-p", "Active", "-p", "User"]).output() else { return false };
    let says = |line: &str| shown.stdout.split(|b| *b == b'\n').any(|l| l == line.as_bytes());
    shown.status.success() && says("Active=yes") && says(&format!("User={uid}"))
}

#[derive(Debug, PartialEq)]
enum Key {
    Digit(u8),
    Back,
    Enter,
    Escape,
    /// Any other key that types something.
    Letter,
    Console(u32),
    Other,
}

const CTRL: [u16; 2] = [29, 97];
const ALT: [u16; 2] = [56, 100];
const SUPER: [u16; 2] = [125, 126];

/// By the key's place, as printed on nearly every keyboard, so the layout and Num Lock don't matter.
fn key(code: u16, consoles: bool) -> Key {
    const PAD: [u16; 10] = [82, 79, 80, 81, 75, 76, 77, 71, 72, 73];
    match code {
        59..=68 if consoles => Key::Console(u32::from(code) - 58),
        87 | 88 if consoles => Key::Console(u32::from(code) - 76),
        2..=10 => Key::Digit(b'0' + (code - 1) as u8),
        11 => Key::Digit(b'0'),
        14 => Key::Back,
        28 | 96 => Key::Enter,
        1 => Key::Escape,
        12 | 13 | 16..=27 | 30..=41 | 43..=53 | 55 | 74 | 78 | 83 | 86 | 89 | 98 | 117 | 121 | 124 => Key::Letter,
        _ => PAD.iter().position(|p| *p == code).map_or(Key::Other, |digit| Key::Digit(b'0' + digit as u8)),
    }
}

/// The digits so far. Cleared from memory when they are no longer needed.
#[derive(Default)]
struct Digits(Vec<u8>);

impl Digits {
    fn wipe(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
        self.0.clear();
    }
}

impl Drop for Digits {
    fn drop(&mut self) {
        self.wipe();
    }
}

/// What the tray and the watch on the desktop tell the thread that has the keyboard.
struct Wishes {
    stop: AtomicBool,
    enter: AtomicBool,
    minutes: AtomicU32,
}

/// Keeps two boxes from having the keyboard at once, and gives it back for a while in between.
#[derive(Default)]
pub struct Turns(Mutex<(bool, Option<Instant>)>);

pub struct Turn(Arc<Turns>);

impl Turns {
    /// Waits until the desktop had the keyboard for long enough. None while another box has it.
    async fn take(self: &Arc<Self>) -> Option<Turn> {
        loop {
            let rest = {
                let mut turns = self.0.lock().unwrap_or_else(|e| e.into_inner());
                let rest = turns.1.map_or(Duration::ZERO, |ended| PAUSE.saturating_sub(ended.elapsed()));
                if turns.0 {
                    return None;
                }
                if rest.is_zero() {
                    turns.0 = true;
                    return Some(Turn(Arc::clone(self)));
                }
                rest
            };
            tokio::time::sleep(rest).await;
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) = (false, Some(Instant::now()));
    }
}

/// The keyboards with digits, by name.
fn present(places: &Places) -> BTreeSet<String> {
    let has_digits = |name: &str| {
        let keys = fs::read_to_string(places.input_info.join(name).join("device/capabilities/key")).unwrap_or_default();
        let words: Vec<u64> = keys.split_whitespace().rev().map(|w| u64::from_str_radix(w, 16).unwrap_or(0)).collect();
        (0..128u16).any(|code| matches!(key(code, false), Key::Digit(_)) && words.get(usize::from(code / 64)).is_some_and(|w| w >> (code % 64) & 1 == 1))
    };
    fs::read_dir(&places.input)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.starts_with("event") && has_digits(name))
        .collect()
}

fn open(places: &Places, name: &str) -> io::Result<File> {
    File::options().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_NOFOLLOW).open(places.input.join(name))
}

/// Whether the kernel says that every connected monitor is off. A key then only turns them on, and is no part of the PIN.
fn dark(places: &Places) -> bool {
    let says = |screen: &Path, what: &str| fs::read_to_string(screen.join(what)).unwrap_or_default().trim().to_string();
    let screens = fs::read_dir(&places.screens).into_iter().flatten().flatten().map(|e| e.path());
    let mut connected = screens.filter(|s| says(s, "status") == "connected").peekable();
    connected.peek().is_some() && connected.all(|s| says(&s, "dpms") == "Off")
}

/// The keyboards, while only vesperd gets their keys.
struct Held<'a> {
    kernel: &'a dyn Keyboards,
    places: &'a Places,
    keyboards: BTreeMap<String, File>,
}

impl<'a> Held<'a> {
    /// Takes every keyboard, or none when one of them can't be had. Waits until no key is down, so the desktop never
    /// keeps a key it saw pressed.
    fn take(kernel: &'a dyn Keyboards, places: &'a Places, wishes: &Wishes) -> io::Result<Self> {
        let names = present(places);
        let keyboards = names.into_iter().map(|name| open(places, &name).map(|f| (name, f))).collect::<io::Result<BTreeMap<_, _>>>()?;
        if keyboards.is_empty() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let held = Self { kernel, places, keyboards };
        let started = Instant::now();
        while started.elapsed() < ALL_UP && !wishes.stop.load(Ordering::Relaxed) {
            if !held.any_down()? {
                for keyboard in held.keyboards.values() {
                    kernel.grab(keyboard, true)?;
                }
                // One may have gone down in between.
                if !held.any_down()? {
                    for keyboard in held.keyboards.values() {
                        while !read_keys(keyboard)?.is_empty() {}
                    }
                    return Ok(held);
                }
                for keyboard in held.keyboards.values() {
                    kernel.grab(keyboard, false)?;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(io::ErrorKind::TimedOut.into())
    }

    fn any_down(&self) -> io::Result<bool> {
        for keyboard in self.keyboards.values() {
            if self.kernel.any_key_down(keyboard)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Lets go of keyboards that were unplugged and takes new ones.
    fn follow(&mut self) -> io::Result<()> {
        let now = present(self.places);
        self.keyboards.retain(|name, _| now.contains(name));
        for name in now {
            if !self.keyboards.contains_key(&name) {
                let keyboard = open(self.places, &name)?;
                self.kernel.grab(&keyboard, true)?;
                self.keyboards.insert(name, keyboard);
            }
        }
        if self.keyboards.is_empty() { Err(io::ErrorKind::NotFound.into()) } else { Ok(()) }
    }

    /// The keys since the last call, as code and value. Waits up to a tenth of a second for one.
    fn keys(&self) -> io::Result<Vec<(u16, i32)>> {
        let mut asks: Vec<_> = self.keyboards.values().map(|f| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
        // SAFETY: `asks` is a valid array of that many pollfds for the length of the call.
        unsafe { libc::poll(asks.as_mut_ptr(), asks.len() as libc::nfds_t, 100) };
        let mut keys = Vec::new();
        for (keyboard, ask) in self.keyboards.values().zip(&asks) {
            if ask.revents != 0 {
                match read_keys(keyboard) {
                    // Unplugged. `follow` lets go of it.
                    Err(e) if e.raw_os_error() == Some(libc::ENODEV) => {}
                    found => keys.extend(found?),
                }
            }
        }
        Ok(keys)
    }
}

/// Empty when nothing waits. Fails when the kernel had to leave some out.
fn read_keys(mut keyboard: &File) -> io::Result<Vec<(u16, i32)>> {
    const SIZE: usize = size_of::<libc::input_event>();
    let mut buf = [0u8; SIZE * 64];
    let n = match keyboard.read(&mut buf) {
        Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => 0,
        n => n?,
    };
    let mut keys = Vec::new();
    for event in buf[..n].as_chunks::<SIZE>().0 {
        let field = |at: usize| u16::from_ne_bytes([event[at], event[at + 1]]);
        match (field(SIZE - 8), field(SIZE - 6)) {
            (0, 3) => return Err(io::ErrorKind::InvalidData.into()),
            (1, code) => keys.push((code, i32::from_ne_bytes([event[SIZE - 4], event[SIZE - 3], event[SIZE - 2], event[SIZE - 1]]))),
            _ => {}
        }
    }
    buf.fill(0);
    std::hint::black_box(&buf);
    Ok(keys)
}

pub fn entry(state: PinEntryState, digits: usize) -> Response {
    Response::ok(ResponseData::PinEntry { state, digits: digits as u32 })
}

/// Has the keyboard until something ends it. With `only_digits`, letters do nothing, so they
/// can't end the box. `say` answers the tray, and `check` tries a PIN with that many minutes.
fn read_pin(kernel: &dyn Keyboards, places: &Places, only_digits: bool, wishes: &Wishes, say: &dyn Fn(Response), check: &dyn Fn(&str, u32) -> Response) -> Option<PinEntryState> {
    let Ok(mut held) = Held::take(kernel, places, wishes) else { return Some(PinEntryState::Unavailable) };
    let mut pin = Digits(Vec::with_capacity(MAX_DIGITS));
    let mut modifiers = BTreeSet::new();
    let started = Instant::now();
    let (mut last_key, mut looked) = (started, started);
    let mut woken: Option<Instant> = None;
    let mut pressed = started;
    let mut partial = false; // digits were lost at a dark screen, and more of the same PIN may come
    say(entry(PinEntryState::Reading, 0));
    loop {
        if wishes.stop.load(Ordering::Relaxed) {
            return Some(PinEntryState::Unavailable);
        }
        if last_key.elapsed() >= IDLE || started.elapsed() >= LONGEST {
            return Some(PinEntryState::Waited);
        }
        if looked.elapsed() >= Duration::from_millis(200) {
            looked = Instant::now();
            if held.follow().is_err() {
                return Some(PinEntryState::Unavailable);
            }
        }
        let Ok(mut keys) = held.keys() else { return Some(PinEntryState::Unavailable) };
        if wishes.enter.swap(false, Ordering::Relaxed) {
            keys.push((28, 1));
        }
        for key_event in &mut keys {
            let (code, value) = std::mem::take(key_event);
            last_key = Instant::now();
            if value != 0 {
                partial &= pressed.elapsed() < ANEW;
                pressed = last_key;
            }
            if [CTRL, ALT, SUPER].iter().any(|m| m.contains(&code)) {
                if value == 0 { modifiers.remove(&code) } else { modifiers.insert(code) };
                if value == 1 { say(entry(PinEntryState::Reading, pin.0.len())) }
                continue;
            }
            let consoles = CTRL.iter().any(|c| modifiers.contains(c)) && ALT.iter().any(|c| modifiers.contains(c));
            let before = pin.0.len();
            let key = key(code, consoles);
            let wakes = value != 0 && dark(places) && woken.get_or_insert_with(Instant::now).elapsed() < WAKING;
            match key {
                // Without this key, the digits so far are no whole PIN.
                _ if wakes && !matches!(key, Key::Console(_)) => {
                    partial = !matches!(key, Key::Enter) && (partial || before > 0 || matches!(key, Key::Digit(_)));
                    pin.wipe();
                }
                Key::Back if value != 0 && modifiers.is_empty() => {
                    pin.0.pop();
                    partial &= !pin.0.is_empty();
                }
                _ if value != 1 => {}
                Key::Digit(digit) if pin.0.len() < MAX_DIGITS => pin.0.push(digit),
                Key::Escape => return Some(PinEntryState::Escape),
                // A letter with one of those is a shortcut, like Backspace above.
                Key::Letter if !only_digits && modifiers.is_empty() => return Some(PinEntryState::Letter),
                Key::Console(number) => {
                    drop(held);
                    if let Err(e) = kernel.show_console(number) {
                        tracing::warn!("could not switch to console {number}: {e}");
                    }
                    return Some(PinEntryState::Unavailable);
                }
                // The rest of a PIN is wrong for sure, so it doesn't count as a wrong try.
                Key::Enter if partial => {
                    partial = false;
                    pin.wipe();
                }
                Key::Enter if before > 0 => {
                    let answer = check(std::str::from_utf8(&pin.0).unwrap_or_default(), wishes.minutes.load(Ordering::Relaxed));
                    pin.wipe();
                    // After a wrong PIN, or too many, someone may already be typing the next one.
                    let again = matches!(answer, Response::Error { code: ErrorCode::InvalidPin | ErrorCode::RateLimited, .. });
                    say(answer);
                    if !again {
                        return None;
                    }
                    last_key = Instant::now();
                }
                _ => {}
            }
            // The tray hears of every key, because the desktop gets none and would think nobody is there.
            if value == 1 || pin.0.len() != before {
                say(entry(PinEntryState::Reading, pin.0.len()));
            }
        }
    }
}

/// Takes a line from the tray: new minutes, or `enter` for its button. False once the box is closed.
async fn hear(lines: &mut Take<BufReader<OwnedReadHalf>>, line: &mut Vec<u8>, wishes: &Wishes) -> bool {
    // An answer to the tray can interrupt this, and `line` then keeps what came so far.
    lines.set_limit((MAX_LINE - line.len()) as u64);
    if !lines.read_until(b'\n', line).await.is_ok_and(|n| n > 0) || line.last() != Some(&b'\n') {
        return false;
    }
    let wish = std::str::from_utf8(line).unwrap_or_default().trim();
    if wish == "enter" {
        wishes.enter.store(true, Ordering::Relaxed);
    } else if let Ok(minutes) = wish.parse() {
        wishes.minutes.store(minutes, Ordering::Relaxed);
    }
    line.clear();
    true
}

/// Answers one PIN box until it closes.
pub async fn serve(state: Arc<DaemonState>, peer: PeerIdentity, minutes: u32, target: Option<String>, reader: BufReader<OwnedReadHalf>, mut writer: OwnedWriteHalf) {
    let desktop = match state.pin_box_desktop(&peer) {
        Ok(desktop) => desktop,
        Err(refusal) => {
            let _ = write_json_line(&mut writer, &refusal).await;
            return;
        }
    };
    let wishes = Arc::new(Wishes { stop: AtomicBool::new(false), enter: AtomicBool::new(false), minutes: AtomicU32::new(minutes) });
    let mut lines = reader.take(0);
    let mut line = Vec::new();
    let turn = loop {
        tokio::select! {
            turn = state.pin_turns.take() => break turn,
            open = hear(&mut lines, &mut line, &wishes) => if !open { return },
        }
    };
    let Some(turn) = turn else {
        let _ = write_json_line(&mut writer, &entry(PinEntryState::Unavailable, 0)).await;
        return;
    };
    let (answers, mut answered) = mpsc::unbounded_channel();
    {
        let (state, wishes) = (Arc::clone(&state), Arc::clone(&wishes));
        std::thread::spawn(move || {
            let _turn = turn;
            hold(&state, &peer, &desktop, target.as_deref(), &wishes, &answers);
        });
    }
    loop {
        tokio::select! {
            answer = answered.recv() => match answer {
                Some(answer) => if write_json_line(&mut writer, &answer).await.is_err() { break },
                None => break,
            },
            open = hear(&mut lines, &mut line, &wishes) => if !open { break },
        }
    }
    wishes.stop.store(true, Ordering::Relaxed);
    let _ = writer.shutdown().await;
}

/// The desktop a PIN box is on.
pub struct Desktop {
    pub session: String,
    pub uid: u32,
    pub blocked: bool,
}

fn hold(state: &Arc<DaemonState>, peer: &PeerIdentity, desktop: &Desktop, target: Option<&str>, wishes: &Arc<Wishes>, answers: &UnboundedSender<Response>) {
    let say = |answer| { let _ = answers.send(answer); };
    if !state.pin_box_in_front(desktop) {
        return say(entry(PinEntryState::Unavailable, 0));
    }
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut looked = Instant::now();
            while !wishes.stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
                if looked.elapsed() >= Duration::from_secs(1) {
                    if !state.pin_box_in_front(desktop) {
                        wishes.stop.store(true, Ordering::Relaxed);
                    }
                    looked = Instant::now();
                }
            }
        });
        let ended = read_pin(&*state.keyboards, &state.idle_lock_places, state.pin_has_only_digits(), wishes, &say, &|pin, minutes| state.try_pin(peer, pin, minutes, target));
        wishes.stop.store(true, Ordering::Relaxed);
        if let Some(ended) = ended {
            say(entry(ended, 0));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::idle_lock::fake;
    use std::cell::{Cell, RefCell};
    use std::sync::atomic::AtomicUsize;
    use tokio::net::UnixStream;
    use vesper_common::db::Store;
    use vesper_common::protocol::{DaySchedule, Request};

    /// A kernel whose keyboards can be busy or have a key down.
    #[derive(Default)]
    struct FakeKernel {
        grabs: AtomicUsize,
        /// Refuses from this many grabs on.
        busy_after: Mutex<Option<usize>>,
        down: AtomicBool,
        shown: Mutex<Vec<u32>>,
    }

    impl Keyboards for FakeKernel {
        fn grab(&self, _: &File, on: bool) -> io::Result<()> {
            if on && self.busy_after.lock().unwrap().is_some_and(|n| self.grabs.load(Ordering::SeqCst) >= n) {
                return Err(io::Error::from_raw_os_error(libc::EBUSY));
            }
            self.grabs.fetch_add(usize::from(on), Ordering::SeqCst);
            Ok(())
        }
        fn any_key_down(&self, _: &File) -> io::Result<bool> {
            Ok(self.down.load(Ordering::SeqCst))
        }
        fn show_console(&self, number: u32) -> io::Result<()> {
            self.shown.lock().unwrap().push(number);
            Ok(())
        }
    }

    // As a USB keyboard lists them. A mouse has only buttons, and a power button one key.
    const ALL_KEYS: &str = "1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe";

    fn plug_in(desktop: &fake::Desktop, name: &str, keys: &str) {
        desktop.plug_in(name, "120013");
        fs::write(desktop.places.input_info.join(name).join("device/capabilities/key"), format!("{keys}\n")).unwrap();
    }

    fn desktop() -> fake::Desktop {
        let desktop = fake::Desktop::new();
        fs::write(desktop.places.input_info.join("event0/device/capabilities/key"), ALL_KEYS).unwrap();
        desktop.say(r#"{"locked": false}"#);
        desktop
    }

    fn event(kind: u16, code: u16, value: i32) -> Vec<u8> {
        let mut event = vec![0; size_of::<libc::input_event>() - 8];
        event.extend([kind.to_ne_bytes(), code.to_ne_bytes()].concat());
        event.extend(value.to_ne_bytes());
        event
    }

    fn tap(desktop: &fake::Desktop, name: &str, codes: &[u16]) {
        for code in codes {
            desktop.send(name, &[event(1, *code, 1), event(0, 0, 0), event(1, *code, 0), event(0, 0, 0)].concat());
        }
    }

    fn wishes() -> Wishes {
        Wishes { stop: AtomicBool::new(false), enter: AtomicBool::new(false), minutes: AtomicU32::new(30) }
    }

    /// Opens a box and calls `then` for every answer. Returns the end, the number of digits after each key and the
    /// PINs that were tried.
    fn entered(desktop: &fake::Desktop, kernel: &FakeKernel, wishes: &Wishes, then: impl Fn(usize)) -> (Option<PinEntryState>, Vec<u32>, Vec<(String, u32)>) {
        let (counts, tried) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
        let ended = read_pin(kernel, &desktop.places, false, wishes, &|answer| {
            if let Response::Ok { data: ResponseData::PinEntry { state: PinEntryState::Reading, digits } } = answer {
                counts.borrow_mut().push(digits);
                then(counts.borrow().len());
            }
        }, &|pin, minutes| {
            tried.borrow_mut().push((pin.to_string(), minutes));
            match pin {
                "4829150" => Response::ok(ResponseData::LockScreenNoted),
                "22" => Response::err(ErrorCode::RateLimited, "Too many failed PIN attempts."),
                "33" => Response::err(ErrorCode::PinNotConfigured, "Parent PIN has not been configured yet."),
                _ => Response::err(ErrorCode::InvalidPin, "Incorrect parent PIN."),
            }
        });
        (ended, counts.into_inner(), tried.into_inner())
    }

    #[test]
    fn digits_from_every_keyboard_make_one_pin() {
        let desktop = desktop();
        plug_in(&desktop, "event1", "c000 0 0 0"); // Media keys only.
        plug_in(&desktop, "event2", "e080ffdf01cfffff fffffffffffffffe");
        plug_in(&desktop, "event3", "10000000000000 0"); // A power button.
        let kernel = FakeKernel::default();
        let (ended, counts, tried) = entered(&desktop, &kernel, &wishes(), |n| if n == 1 {
            tap(&desktop, "event0", &[5, 9, 3, 10, 14, 10, 42, 15]); // 4 8 2 9, backspace, 9, Shift and Tab
            std::thread::sleep(Duration::from_millis(300));
            tap(&desktop, "event2", &[79, 76, 82, 96]); // 1 5 0 on the pad, and its Enter
        });
        assert_eq!(ended, None, "the right PIN ends it");
        assert_eq!(counts, [0, 1, 2, 3, 4, 3, 4, 4, 4, 5, 6, 7]);
        assert_eq!(tried, [("4829150".to_string(), 30)]);
        assert_eq!(kernel.grabs.load(Ordering::SeqCst), 2, "only the two with digits");
    }

    #[test]
    fn after_a_wrong_pin_the_next_one_starts_empty() {
        let desktop = desktop();
        let wishes = wishes();
        let (ended, _, tried) = entered(&desktop, &FakeKernel::default(), &wishes, |n| if n == 1 {
            tap(&desktop, "event0", &[28, 2, 2, 28, 3, 3, 28, 2, 28, 4, 4, 28, 2, 28]); // Enter alone does nothing.
        });
        let tried: Vec<_> = tried.iter().map(|(pin, _)| pin.as_str()).collect();
        assert_eq!((ended, tried), (None, vec!["11", "22", "1", "33"]), "it goes on after too many, and ends without a PIN to check");

        // The button in the box, with other minutes.
        let (ended, counts, tried) = entered(&desktop, &FakeKernel::default(), &wishes, |n| match n {
            1 => tap(&desktop, "event0", &[5, 9, 3, 10, 2, 6, 11]),
            8 => {
                wishes.minutes.store(60, Ordering::Relaxed);
                wishes.enter.store(true, Ordering::Relaxed);
            }
            _ => {}
        });
        assert_eq!((ended, counts.last(), tried), (None, Some(&7), vec![("4829150".to_string(), 60)]));
    }

    #[test]
    fn everything_that_gives_the_keyboard_back() {
        type Then = fn(&fake::Desktop, &Wishes);
        let ends: [(&str, Then, PinEntryState); 10] = [
            ("Escape", |d, _| tap(d, "event0", &[2, 1]), PinEntryState::Escape),
            ("a letter", |d, _| tap(d, "event0", &[2, 30, 3]), PinEntryState::Letter),
            ("no key for a while", |_, _| {}, PinEntryState::Waited),
            ("the box closes or the desktop leaves the screen", |_, w| w.stop.store(true, Ordering::Relaxed), PinEntryState::Unavailable),
            ("the only keyboard is unplugged", |d, _| fs::remove_file(d.places.input.join("event0")).unwrap(), PinEntryState::Unavailable),
            ("keys were lost", |d, _| d.send("event0", &event(0, 3, 0)), PinEntryState::Unavailable),
            ("F1 alone does nothing", |d, _| tap(d, "event0", &[59, 88]), PinEntryState::Waited),
            ("a shortcut", |d, _| {
                for modifier in [29, 56, 125] {
                    d.send("event0", &event(1, modifier, 1));
                    tap(d, "event0", &[37]);
                    d.send("event0", &event(1, modifier, 0));
                }
            }, PinEntryState::Waited),
            ("a letter after a shortcut", |d, _| {
                d.send("event0", &event(1, 125, 1));
                tap(d, "event0", &[37]);
                d.send("event0", &event(1, 125, 0));
                tap(d, "event0", &[37]);
            }, PinEntryState::Letter),
            ("Ctrl let go before F3", |d, _| {
                d.send("event0", &[event(1, 29, 1), event(1, 56, 1), event(1, 29, 0)].concat());
                tap(d, "event0", &[61]);
            }, PinEntryState::Waited),
        ];
        for (what, then, end) in ends {
            let (desktop, wishes, kernel) = (desktop(), wishes(), FakeKernel::default());
            let (ended, _, tried) = entered(&desktop, &kernel, &wishes, |n| if n == 1 { then(&desktop, &wishes) });
            assert_eq!(ended, Some(end), "{what}");
            assert!(tried.is_empty() && kernel.shown.lock().unwrap().is_empty(), "{what}");
        }

        for (codes, console) in [([29, 56, 59], 1), ([97, 100, 61], 3), ([56, 29, 68], 10), ([29, 56, 87], 11), ([29, 56, 88], 12)] {
            let (desktop, kernel) = (desktop(), FakeKernel::default());
            let (ended, ..) = entered(&desktop, &kernel, &wishes(), |n| if n == 1 {
                desktop.send("event0", &codes.map(|code| event(1, code, 1)).concat());
            });
            assert_eq!((ended, kernel.shown.lock().unwrap().as_slice()), (Some(PinEntryState::Unavailable), &[console][..]));
        }

        // Someone who keeps typing has it for a while, too.
        let desktop = desktop();
        let started = Instant::now();
        let (ended, ..) = entered(&desktop, &FakeKernel::default(), &wishes(), |_| {
            std::thread::sleep(Duration::from_millis(100));
            tap(&desktop, "event0", if started.elapsed().as_millis() % 200 < 100 { &[2] } else { &[14, 2] });
        });
        assert_eq!(ended, Some(PinEntryState::Waited));
        assert!(started.elapsed() >= LONGEST);
    }

    #[test]
    fn a_shortcut_with_backspace_deletes_nothing() {
        let desktop = desktop();
        let (ended, _, tried) = entered(&desktop, &FakeKernel::default(), &wishes(), |n| if n == 1 {
            tap(&desktop, "event0", &[5, 9, 3, 10, 2, 6, 11, 11]);
            for modifier in [29, 97, 56, 100, 125, 126] {
                // Held down until it repeats.
                desktop.send("event0", &[event(1, modifier, 1), event(1, 14, 1), event(1, 14, 2), event(1, 14, 0), event(1, modifier, 0)].concat());
            }
            tap(&desktop, "event0", &[14, 28]); // Alone it deletes the last 0.
        });
        assert_eq!((ended, tried), (None, vec![("4829150".to_string(), 30)]));
    }

    fn screen(desktop: &fake::Desktop, name: &str, status: &str, dpms: &str) {
        let screen = desktop.places.screens.join(name);
        fs::create_dir_all(&screen).unwrap();
        for (what, says) in [("status", status), ("dpms", dpms)] {
            fs::write(screen.join(what), format!("{says}\n")).unwrap();
        }
    }

    /// A child's program could do that to keep the PIN out.
    #[test]
    fn a_screen_that_keeps_going_dark_takes_digits_only_once() {
        let desktop = desktop();
        screen(&desktop, "card1-DP-1", "connected", "Off");
        const PIN: [u16; 8] = [5, 9, 3, 10, 2, 6, 11, 28];
        let (ended, counts, tried) = entered(&desktop, &FakeKernel::default(), &wishes(), |n| {
            match n {
                1 => return tap(&desktop, "event0", &[5]), // Only wakes the screen.
                2 => std::thread::sleep(WAKING),
                _ => {}
            }
            screen(&desktop, "card1-DP-1", "connected", if n % 2 == 0 { "On" } else { "Off" });
            if let Some(key) = PIN.get(n - 2) { tap(&desktop, "event0", &[*key]); }
        });
        assert_eq!((ended, tried), (None, vec![("4829150".to_string(), 30)]));
        assert_eq!(counts, [0, 0, 1, 2, 3, 4, 5, 6, 7]);

        // Nothing is left of a PIN whose Enter only woke the screen, so the next one is right.
        let (ended, counts, tried) = entered(&desktop, &FakeKernel::default(), &wishes(), |n| {
            screen(&desktop, "card1-DP-1", "connected", if n == 3 { "Off" } else { "On" });
            match n {
                1 => tap(&desktop, "event0", &[5]),
                2 => tap(&desktop, "event0", &[9]),
                3 => tap(&desktop, "event0", &[28]),
                4 => tap(&desktop, "event0", &PIN),
                _ => {}
            }
        });
        assert_eq!((ended, tried), (None, vec![("4829150".to_string(), 30)]));
        assert_eq!(counts[..5], [0, 1, 2, 0, 1]);
    }

    #[test]
    fn the_rest_of_a_pin_is_no_wrong_try_after_a_dark_screen() {
        const SHIFT: u16 = 42;
        const PIN: [u16; 8] = [5, 9, 3, 10, 2, 6, 11, 28];
        let after = |n: usize| (n, ANEW + Duration::from_millis(200));
        let right = vec![("4829150".to_string(), 30)];
        // The keys, how many of them were pressed when the screen went dark, a wait before one of them, and the PINs tried.
        // The first key at the dark screen lights it. A second PIN shows that the box still works.
        for (what, keys, dark, wait, tries) in [
            ("a digit is lost, and Enter comes with the rest", [&PIN[..], &PIN].concat(), 3, None, right.clone()),
            ("the first digit is lost", [&PIN[..], &PIN].concat(), 0, None, right.clone()),
            ("Shift wipes the first digits", [&PIN[..2], &[SHIFT], &PIN[2..], &PIN].concat(), 2, None, right.clone()),
            ("a digit wakes it, then a wait", [&[5], &PIN[..]].concat(), 0, Some(after(1)), right.clone()),
            ("a digit wakes it, no wait", [&[5], &PIN[..], &PIN].concat(), 0, None, right.clone()),
            ("Enter wakes it, no wait", [&PIN[..], &PIN].concat(), 7, None, right.clone()),
            ("Shift wakes it, no wait", [&[SHIFT], &PIN[..]].concat(), 0, None, right.clone()),
            ("the rest is deleted, no wait", [&[5, 9, 14], &PIN[..]].concat(), 0, None, right.clone()),
            ("the screen stays lit", [&[5, 28], &PIN[..]].concat(), 99, None, vec![("4".to_string(), 30), right[0].clone()]),
        ] {
            let desktop = desktop();
            screen(&desktop, "card1-DP-1", "connected", "On");
            let (ended, counts, tried) = entered(&desktop, &FakeKernel::default(), &wishes(), |n| {
                let pressed = n - 1;
                screen(&desktop, "card1-DP-1", "connected", if pressed == dark { "Off" } else { "On" });
                if let Some((_, long)) = wait.filter(|w| w.0 == pressed) { std::thread::sleep(long); }
                if let Some(key) = keys.get(pressed) { tap(&desktop, "event0", &[*key]); }
            });
            assert_eq!((ended, tried), (None, tries), "{what}");
            if dark == 3 { assert_eq!(counts[..10], [0, 1, 2, 3, 0, 1, 2, 3, 0, 1], "{what}"); }
        }
    }

    #[test]
    fn a_key_at_a_dark_screen_is_no_part_of_the_pin() {
        // A socket without a monitor and the graphics card itself don't count.
        // The rest of the PIN is tried only after a wait, when it could be a new one.
        for (second, lit, wakes, digits) in [("On", true, true, Some("482915")), ("Off", false, true, None), ("Off", false, false, Some("2915"))] {
            let desktop = desktop();
            screen(&desktop, "card1-HDMI-A-1", "disconnected", "On");
            fs::create_dir_all(desktop.places.screens.join("card1")).unwrap();
            screen(&desktop, "card1-DP-1", "connected", "Off");
            screen(&desktop, "card1-DP-2", "connected", second);
            let (ended, counts, tried) = entered(&desktop, &FakeKernel::default(), &wishes(), |n| match n {
                // Not even Escape or a letter closes the box while it can't be seen.
                1 => tap(&desktop, "event0", if lit { &[5, 9] } else { &[1, 30, 5, 9] }),
                n if n == if lit { 3 } else { 5 } => {
                    if wakes { screen(&desktop, "card1-DP-2", "connected", "On") } else { std::thread::sleep(WAKING) }
                    tap(&desktop, "event0", &[3, 10, 2, 6, 28]);
                }
                _ => {}
            });
            assert_eq!((ended, tried), (Some(PinEntryState::Waited), digits.map(|d| (d.to_string(), 30)).into_iter().collect()));
            assert_eq!(counts[..5], if lit { [0, 1, 2, 3, 4] } else { [0; 5] }, "the tray hears of each key");
        }
        assert!(!dark(&desktop().places), "a computer that doesn't tell");
    }

    #[test]
    fn letters_do_nothing_when_the_pin_has_only_digits() {
        let desktop = desktop();
        let (said, tried) = (Cell::new(0), RefCell::new(Vec::new()));
        let ended = read_pin(&FakeKernel::default(), &desktop.places, true, &wishes(), &|_| {
            said.set(said.get() + 1);
            if said.get() == 1 { tap(&desktop, "event0", &[30, 2, 57, 3, 44, 28]) } // A 1 space 2 Z Enter
        }, &|pin, _| { tried.borrow_mut().push(pin.to_string()); Response::ok(ResponseData::LockScreenNoted) });
        assert_eq!((ended, tried.into_inner()), (None, vec!["12".to_string()]));
    }

    #[test]
    fn without_every_keyboard_there_is_no_pin_box() {
        let open = |desktop: &fake::Desktop, kernel: &FakeKernel| entered(desktop, kernel, &wishes(), |_| panic!("it must not read")).0;
        let two = || { let d = desktop(); plug_in(&d, "event1", ALL_KEYS); d };
        for busy_after in [0, 1] {
            let kernel = FakeKernel { busy_after: Mutex::new(Some(busy_after)), ..Default::default() };
            assert_eq!(open(&two(), &kernel), Some(PinEntryState::Unavailable), "another program has keyboard {busy_after}");
        }
        let kernel = FakeKernel { down: AtomicBool::new(true), ..Default::default() };
        assert_eq!(open(&two(), &kernel), Some(PinEntryState::Unavailable), "a key that stays down");
        assert_eq!(kernel.grabs.load(Ordering::SeqCst), 0);
        let none = desktop();
        fs::remove_file(none.places.input.join("event0")).unwrap();
        assert_eq!(open(&none, &FakeKernel::default()), Some(PinEntryState::Unavailable), "no keyboard");

        // One plugged in later is taken too, or ends it.
        for (busy_after, end) in [(None, None), (Some(1), Some(PinEntryState::Unavailable))] {
            let desktop = desktop();
            let kernel = FakeKernel { busy_after: Mutex::new(busy_after), ..Default::default() };
            let (ended, _, tried) = entered(&desktop, &kernel, &wishes(), |n| if n == 1 {
                plug_in(&desktop, "event5", ALL_KEYS);
                if busy_after.is_none() {
                    std::thread::sleep(Duration::from_millis(250));
                    tap(&desktop, "event0", &[5, 9, 3, 10]);
                    let codes = [2, 6, 11, 28];
                    // The new one is taken at the next look.
                    desktop.send_later("event5", codes.iter().flat_map(|c| [event(1, *c, 1), event(1, *c, 0)].concat()).collect(), Duration::from_millis(600));
                }
            });
            assert_eq!(ended, end);
            assert_eq!(tried.len(), usize::from(end.is_none()));
        }
    }

    /// A tray's box on a laptop whose child is out of time, and what it is told.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tray_hears_how_many_digits_and_never_which() {
        const TRAY: i32 = 4242;
        const PIN: &str = "864297";
        let desktop = desktop();
        let mut state = DaemonState::new(Store::open_in_memory().unwrap(), 15, 30);
        state.dry_run = true;
        state.started_by_shell = |pid, _| pid == Some(TRAY);
        state.tray_session = |_, _| Some("d".into());
        state.session_active = |id, _| id == "d";
        state.idle_lock_places = desktop.places.clone();
        let kernel = Arc::new(FakeKernel::default());
        state.keyboards = Arc::clone(&kernel) as Arc<dyn Keyboards>;
        let admin = PeerIdentity::synthetic(4_000_000, "parent", true);
        for request in [
            Request::AddChild { username: "alex".into(), uid: Some(desktop.uid), display_name: None },
            Request::SetParentPin { pin: PIN.into(), current_pin: None },
            Request::SetSchedule { username: "alex".into(), schedules: vec![DaySchedule { day_mask: 127, daily_limit_mins: Some(0), allowed_windows: vec![] }] },
        ] {
            let answer = state.handle_request(&admin, request);
            assert!(matches!(answer, Response::Ok { .. }), "{answer:?}");
        }
        let state = Arc::new(state);
        let mut events = state.subscribe();
        let tray = PeerIdentity { pid: Some(TRAY), ..PeerIdentity::synthetic(desktop.uid, "alex", false) };
        let open = |peer: PeerIdentity| {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let (reader, writer) = theirs.into_split();
            tokio::spawn(serve(Arc::clone(&state), peer, 30, None, BufReader::new(reader), writer));
            let (reader, writer) = ours.into_split();
            (BufReader::new(reader).lines(), writer)
        };
        let ended = |line: Option<String>, state: &str| assert!(line.as_ref().is_some_and(|l| l.contains(&format!(r#""state":"{state}""#))), "{line:?}");

        // A program that isn't the tray, and another account.
        for peer in [PeerIdentity { pid: Some(1), ..tray.clone() }, PeerIdentity { uid: desktop.uid + 1, ..tray.clone() }] {
            let (mut lines, _writer) = open(peer);
            assert!(lines.next_line().await.unwrap().unwrap().contains("forbidden"));
            assert_eq!(lines.next_line().await.unwrap(), None);
        }

        let (mut lines, mut writer) = open(tray.clone());
        let mut told = vec![lines.next_line().await.unwrap().unwrap()];
        ended(told.last().cloned(), "reading");
        // Only one box at a time.
        ended(open(tray.clone()).0.next_line().await.unwrap(), "unavailable");
        tap(&desktop, "event0", &[9, 7, 5, 3, 10, 9, 28]); // 864298 is wrong.
        while !told.last().unwrap().contains("Incorrect") { told.push(lines.next_line().await.unwrap().unwrap()); }
        writer.write_all(b"60\n").await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        tap(&desktop, "event0", &[9, 7, 5, 3, 10, 8, 28]);
        while let Some(line) = lines.next_line().await.unwrap() { told.push(line); }
        assert!(told.last().unwrap().contains("pin_unlocked") && told.last().unwrap().contains(r#""delta_mins":60"#), "{told:?}");
        assert_eq!(told.len(), 1 + 6 + 2 + 6 + 1);

        // Nothing that is told, sent or kept has a digit of either PIN.
        while let Ok(event) = events.try_recv() { told.push(serde_json::to_string(&event).unwrap()); }
        told.push(serde_json::to_string(&state.handle_request(&admin, Request::GetAudit { limit: 100 })).unwrap());
        for start in ["8642", "6429"] {
            assert!(told.iter().all(|t| !t.contains(start)), "{told:?}");
        }

        // The desktop has the keyboard for a while before the next box can. One that is closed meanwhile never gets it.
        let grabs = kernel.grabs.load(Ordering::SeqCst);
        let (lines, mut writer) = open(tray.clone());
        writer.write_all(b"60\n").await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop((lines, writer));
        tokio::time::sleep(PAUSE + Duration::from_millis(300)).await;
        assert_eq!(kernel.grabs.load(Ordering::SeqCst), grabs);
        let (mut lines, writer) = open(tray.clone());
        let soon = tokio::time::timeout(Duration::from_secs(1), lines.next_line()).await;
        ended(soon.expect("it had no turn, so there is no new pause").unwrap(), "reading");
        drop((lines, writer));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let paused = Instant::now();
        let (mut lines, mut writer) = open(tray.clone());
        writer.write_all(b"15\n").await.unwrap();
        assert!(tokio::time::timeout(PAUSE - Duration::from_millis(600), lines.next_line()).await.is_err());
        ended(lines.next_line().await.unwrap(), "reading");
        assert!(paused.elapsed() < PAUSE + Duration::from_millis(300), "{:?}", paused.elapsed());
        // Omarchy's lock comes up.
        desktop.say(r#"{"locked": true}"#);
        ended(lines.next_line().await.unwrap(), "unavailable");
        drop(writer);
        tokio::time::sleep(PAUSE + Duration::from_millis(200)).await;
        ended(open(tray.clone()).0.next_line().await.unwrap(), "unavailable");
        desktop.say(r#"{"locked": false}"#);

        // The tray's box closes, and a parent lets the child in from a phone.
        tokio::time::sleep(PAUSE + Duration::from_millis(200)).await;
        let (mut lines, mut writer) = open(tray.clone());
        ended(lines.next_line().await.unwrap(), "reading");
        // A line that never ends closes it too, also when it comes in parts.
        writer.write_all(&[b'1'; 20]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        tap(&desktop, "event0", &[2]);
        ended(lines.next_line().await.unwrap(), "reading");
        writer.write_all(&[b'1'; 20]).await.unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(1), lines.next_line()).await;
        assert_eq!(closed.expect("the box is still open").unwrap(), None);
        drop((lines, writer));
        tokio::time::sleep(PAUSE + Duration::from_millis(500)).await;
        state.handle_request(&admin, Request::LockChild { username: "alex".into(), minutes: None });
        let (mut lines, _writer) = open(tray);
        ended(lines.next_line().await.unwrap(), "reading");
        state.handle_request(&admin, Request::UnlockChild { username: "alex".into() });
        ended(lines.next_line().await.unwrap(), "unavailable");
    }
}
