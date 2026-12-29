//! Whether Omarchy's own lock covers a child's screen while nobody is at the computer. Vesper's lock screen can't
//! confirm itself under that lock, so its missing time stands still until someone is back.
//!
//! Both have to hold: the child's desktop says it is locked, and root sees no input from the computer's devices.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::sessions::runs_trusted_binary;

/// How long the desktop has to answer.
const ANSWER_WAIT: Duration = Duration::from_secs(2);
const MAX_ANSWER: u64 = 4096;
/// How long the last "locked" counts when the desktop doesn't answer.
const LOCKED_LASTS: Duration = Duration::from_secs(40);
/// How long nobody may have touched the computer. The missing time never goes back, so each touch costs this much.
const UNTOUCHED: Duration = Duration::from_secs(15);

/// Where to look. Tests use their own.
#[derive(Clone)]
pub struct Places {
    pub run_user: PathBuf,
    pub proc: PathBuf,
    pub input: PathBuf,
    pub input_info: PathBuf,
    pub screens: PathBuf,
    /// Who must own Hyprland's program.
    pub trusted_owner: u32,
}

impl Default for Places {
    fn default() -> Self {
        Self { run_user: "/run/user".into(), proc: "/proc".into(), input: "/dev/input".into(), input_info: "/sys/class/input".into(), screens: "/sys/class/drm".into(), trusted_owner: 0 }
    }
}

/// Watches one child's desktop from a thread of its own, so a desktop that doesn't answer holds nothing up.
#[derive(Default)]
pub struct IdleLock {
    job: Option<JoinHandle<Look>>,
    last: Look,
}

/// What the last look found. The devices are open only while the desktop is locked.
#[derive(Default)]
struct Look {
    locked_at: Option<Instant>,
    touched_at: Option<Instant>,
    devices: HashMap<String, File>,
}

#[derive(Debug, PartialEq)]
enum Answer {
    Locked,
    NotLocked,
    None,
}

impl IdleLock {
    /// Whether the desktop was locked with nobody at the computer at the last look. Starts the next look.
    pub fn untouched(&mut self, uid: u32, places: &Places) -> bool {
        if self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            self.last = self.job.take().and_then(|job| job.join().ok()).unwrap_or_default();
        }
        let untouched = self.last.locked() && self.last.touched_at.is_some_and(|t| t.elapsed() >= UNTOUCHED);
        if self.job.is_none() {
            let next = Look { devices: std::mem::take(&mut self.last.devices), ..self.last };
            let places = places.clone();
            self.job = std::thread::Builder::new().name("idle-lock".into()).spawn(move || next.again(uid, &places)).ok();
        }
        untouched
    }

    #[cfg(test)]
    pub fn finish_look(&mut self) {
        if let Some(job) = self.job.take() {
            self.last = job.join().unwrap();
        }
    }

    /// Moves what was seen back by `by`, as if that time had passed.
    #[cfg(test)]
    pub fn backdate(&mut self, by: Duration) {
        self.finish_look();
        self.last.locked_at = self.last.locked_at.map(|t| t - by);
        self.last.touched_at = self.last.touched_at.map(|t| t - by);
    }
}

impl Look {
    fn locked(&self) -> bool {
        self.locked_at.is_some_and(|t| t.elapsed() < LOCKED_LASTS)
    }

    fn again(mut self, uid: u32, places: &Places) -> Self {
        let asked_at = Instant::now();
        match ask(uid, places) {
            Answer::Locked => self.locked_at = Some(asked_at),
            Answer::NotLocked => self.locked_at = None,
            Answer::None => {}
        }
        if !self.locked() {
            return Self::default();
        }
        if touched(&mut self.devices, places) {
            self.touched_at = Some(Instant::now());
        }
        self
    }
}

/// Whether the child's Hyprland says that another lock covers it now.
pub fn locked(uid: u32, places: &Places) -> bool {
    ask(uid, places) == Answer::Locked
}

/// Asks the child's Hyprland whether its session is locked.
fn ask(uid: u32, places: &Places) -> Answer {
    let Ok(desktops) = fs::read_dir(places.run_user.join(uid.to_string()).join("hypr")) else { return Answer::NotLocked };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return Answer::None };
    let asking = async {
        for desktop in desktops.flatten() {
            if let Some(answer) = ask_one(&desktop.path().join(".socket.sock"), uid, places).await {
                return answer;
            }
        }
        Answer::NotLocked
    };
    rt.block_on(async { tokio::time::timeout(ANSWER_WAIT, asking).await }).unwrap_or(Answer::None)
}

/// None when nothing that can be trusted listens at `path`.
async fn ask_one(path: &Path, uid: u32, places: &Places) -> Option<Answer> {
    // Holds on to the socket that was checked, so nothing can take its place before the connection.
    let socket = File::options().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW).open(path).ok()?;
    socket.metadata().ok().filter(|m| m.file_type().is_socket() && m.uid() == uid)?;
    let mut stream = UnixStream::connect(format!("/proc/self/fd/{}", socket.as_raw_fd())).await.ok()?;
    let desktop = places.proc.join(stream.peer_cred().ok()?.pid()?.to_string());
    if !runs_trusted_binary(&desktop, uid, places.trusted_owner, &["Hyprland"]) || !draws_on_the_screen(&desktop) {
        return None;
    }
    let mut answer = Vec::new();
    let asked = async {
        stream.write_all(b"j/locked").await?;
        stream.take(MAX_ANSWER).read_to_end(&mut answer).await
    };
    asked.await.ok()?;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Locked {
        locked: bool,
    }
    Some(if serde_json::from_slice::<Locked>(&answer).is_ok_and(|a| a.locked) { Answer::Locked } else { Answer::NotLocked })
}

/// A Hyprland that runs in a window of another desktop doesn't open the graphics card's main device.
fn draws_on_the_screen(desktop: &Path) -> bool {
    fs::read_dir(desktop.join("fd")).is_ok_and(|fds| {
        fds.flatten().filter_map(|fd| fs::read_link(fd.path()).ok()).any(|to| to.to_str().is_some_and(|to| to.starts_with("/dev/dri/card")))
    })
}

/// Whether anyone used the computer's keyboard, pointer, touchscreen or another device since the last call. Only
/// asks whether something arrived and never reads it, so Vesper doesn't learn what was typed. A device that is new,
/// gone or can't be watched counts as used, and so does a computer without any.
fn touched(devices: &mut HashMap<String, File>, places: &Places) -> bool {
    let present: BTreeSet<String> = fs::read_dir(&places.input)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.starts_with("event") && !moves_by_itself(&places.input_info.join(name).join("device")))
        .collect();
    let before = devices.len();
    devices.retain(|name, _| present.contains(name));
    let mut touched = present.is_empty() || devices.len() < before;
    for name in present {
        if devices.get(&name).is_some_and(|device| !has_news(device)) {
            continue;
        }
        touched = true;
        // A new handle starts empty. Whatever arrives before it is open belongs to the use just seen.
        match File::options().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_NOFOLLOW).open(places.input.join(&name)) {
            Ok(device) => devices.insert(name, device),
            Err(_) => devices.remove(&name),
        };
    }
    touched
}

/// True when something arrived, and also when the device is gone or can't be asked.
fn has_news(device: &File) -> bool {
    let mut ask = libc::pollfd { fd: device.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: `ask` is one valid pollfd for the length of the call, which doesn't wait.
    let ready = unsafe { libc::poll(&mut ask, 1, 0) };
    ready > 0 || ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
}

/// Motion sensors report all the time, and the switches of a lid or a headphone socket aren't someone at the
/// computer. Anything that can't be told counts as a device people use.
fn moves_by_itself(info: &Path) -> bool {
    const ACCELEROMETER: u64 = 1 << 6;
    const SYN: u64 = 1 << 0;
    const SWITCH: u64 = 1 << 5;
    // Both fit in the last of the words the kernel lists.
    let bits = |file: &str| fs::read_to_string(info.join(file)).ok().and_then(|s| u64::from_str_radix(s.split_whitespace().last()?, 16).ok());
    bits("properties").is_some_and(|p| p & ACCELEROMETER != 0) || bits("capabilities/ev").is_some_and(|ev| ev & SWITCH != 0 && ev & !(SYN | SWITCH) == 0)
}

/// Stands in for a child's Hyprland and the computer's input devices.
#[cfg(test)]
pub mod fake {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};

    pub struct Desktop {
        pub dir: tempfile::TempDir,
        pub places: Places,
        pub uid: u32,
        /// What it says next. Without one, it takes the question and never answers.
        pub says: Arc<Mutex<Option<Vec<u8>>>>,
        devices: Mutex<HashMap<String, File>>,
    }

    impl Desktop {
        /// With a keyboard, `event0`.
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            // SAFETY: only reads this process's user number.
            let uid = unsafe { libc::getuid() };
            let at = |p: &str| dir.path().join(p);
            let places = Places { run_user: at("run"), proc: at("proc"), input: at("input"), input_info: at("info"), screens: at("screens"), trusted_owner: uid };
            let me = places.proc.join(std::process::id().to_string());
            for d in [&places.input, &me.join("fd"), &at(&format!("run/{uid}/hypr/a"))] {
                fs::create_dir_all(d).unwrap();
            }
            fs::write(me.join("status"), format!("Uid:\t{uid}\t{uid}\t{uid}\t{uid}\n")).unwrap();
            fs::write(at("Hyprland"), "").unwrap();
            fs::set_permissions(at("Hyprland"), fs::Permissions::from_mode(0o755)).unwrap();
            symlink(at("Hyprland"), me.join("exe")).unwrap();
            symlink("/dev/dri/card1", me.join("fd/7")).unwrap();
            let desktop = Self { dir, places, uid, says: Arc::default(), devices: Mutex::default() };
            desktop.say(r#"{"locked": true}"#);
            let (listener, says) = (UnixListener::bind(desktop.socket()).unwrap(), desktop.says.clone());
            std::thread::spawn(move || {
                let mut kept = Vec::new();
                for mut stream in listener.incoming().flatten() {
                    let answer = says.lock().unwrap().clone();
                    let mut asked = [0; 8];
                    // One that isn't trusted is never asked.
                    if stream.read_exact(&mut asked).is_err() {
                        continue;
                    }
                    assert_eq!(&asked, b"j/locked");
                    match answer {
                        Some(answer) => { let _ = stream.write_all(&answer); }
                        None => kept.push(stream),
                    }
                }
            });
            desktop.plug_in("event0", "120013");
            desktop
        }

        pub fn socket(&self) -> PathBuf {
            self.places.run_user.join(format!("{}/hypr/a/.socket.sock", self.uid))
        }

        /// The desktop's own entry in `/proc`.
        pub fn process(&self) -> PathBuf {
            self.places.proc.join(std::process::id().to_string())
        }

        pub fn say(&self, answer: &str) {
            *self.says.lock().unwrap() = Some(answer.as_bytes().to_vec());
        }

        /// `ev` is what the kernel lists as the kinds of event it sends.
        pub fn plug_in(&self, name: &str, ev: &str) {
            let info = self.places.input_info.join(name).join("device");
            fs::create_dir_all(info.join("capabilities")).unwrap();
            fs::write(info.join("capabilities/ev"), format!("{ev}\n")).unwrap();
            fs::write(info.join("properties"), "0\n").unwrap();
            let path = self.places.input.join(name);
            assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
            let device = File::options().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(&path).unwrap();
            self.devices.lock().unwrap().insert(name.into(), device);
        }

        pub fn press(&self, name: &str) {
            self.send(name, b"k");
        }

        pub fn send(&self, name: &str, bytes: &[u8]) {
            self.devices.lock().unwrap().get_mut(name).unwrap().write_all(bytes).unwrap();
        }

        pub fn send_later(&self, name: &str, bytes: Vec<u8>, wait: Duration) {
            let mut device = self.devices.lock().unwrap()[name].try_clone().unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(wait);
                device.write_all(&bytes).unwrap();
            });
        }

        /// A new handle of a real device starts empty, which this has to arrange.
        pub fn release(&self, name: &str) {
            let _ = self.devices.lock().unwrap().get_mut(name).unwrap().read(&mut [0; 64]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::Desktop;
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    const ALONE: Duration = Duration::from_secs(16);

    /// Looks at the desktop, lets `ALONE` pass, and says whether the missing time would stand still.
    fn stands_still(lock: &mut IdleLock, desktop: &Desktop) -> bool {
        lock.untouched(desktop.uid, &desktop.places);
        lock.backdate(ALONE);
        lock.untouched(desktop.uid, &desktop.places)
    }

    #[test]
    fn only_the_childs_own_hyprland_on_the_screen_is_believed() {
        let first = |desktop: &Desktop| stands_still(&mut IdleLock::default(), desktop);
        assert!(first(&Desktop::new()));

        type Change = fn(&Desktop);
        let refused: [(&str, Change); 9] = [
            ("another program", |d| {
                fs::rename(d.dir.path().join("Hyprland"), d.dir.path().join("python3")).unwrap();
                fs::remove_file(d.process().join("exe")).unwrap();
                symlink(d.dir.path().join("python3"), d.process().join("exe")).unwrap();
            }),
            ("a copy the child can change", |d| fs::set_permissions(d.dir.path().join("Hyprland"), fs::Permissions::from_mode(0o777)).unwrap()),
            ("another account's process", |d| fs::write(d.process().join("status"), format!("Uid:\t{0}\t{0}\t{0}\t{0}\n", d.uid + 1)).unwrap()),
            ("one in a window", |d| {
                fs::remove_file(d.process().join("fd/7")).unwrap();
                symlink("/dev/dri/renderD128", d.process().join("fd/7")).unwrap();
            }),
            ("a link to a socket elsewhere", |d| {
                fs::rename(d.socket(), d.dir.path().join("elsewhere")).unwrap();
                symlink(d.dir.path().join("elsewhere"), d.socket()).unwrap();
            }),
            ("not locked", |d| d.say(r#"{"locked": false}"#)),
            ("more than the answer", |d| d.say(r#"{"locked": true, "more": 1}"#)),
            ("an endless answer", |d| d.say(&format!("{}{}", " ".repeat(5000), r#"{"locked": true}"#))),
            ("no answer", |d| *d.says.lock().unwrap() = None),
        ];
        for (what, change) in refused {
            let desktop = Desktop::new();
            change(&desktop);
            let asked = Instant::now();
            assert!(!first(&desktop), "{what}");
            assert!(asked.elapsed() < Duration::from_secs(10), "{what} holds nothing up");
        }

        // A copy that isn't root's, as on a real computer.
        let mut desktop = Desktop::new();
        desktop.places.trusted_owner = desktop.uid + 1;
        assert!(!first(&desktop));
    }

    #[test]
    fn a_locked_answer_lasts_only_a_while() {
        let desktop = Desktop::new();
        let mut lock = IdleLock::default();
        assert!(stands_still(&mut lock, &desktop));
        *desktop.says.lock().unwrap() = None;
        lock.backdate(ALONE);
        assert!(lock.untouched(desktop.uid, &desktop.places), "a slow desktop, 16 seconds after its last answer");
        lock.backdate(Duration::from_secs(25));
        assert!(!lock.untouched(desktop.uid, &desktop.places), "41 seconds");

        // An answer that it isn't locked ends it at once.
        desktop.say(r#"{"locked": true}"#);
        let mut lock = IdleLock::default();
        assert!(stands_still(&mut lock, &desktop));
        desktop.say(r#"{"locked": false}"#);
        lock.finish_look();
        lock.untouched(desktop.uid, &desktop.places);
        lock.finish_look();
        assert!(!lock.untouched(desktop.uid, &desktop.places));
    }

    #[test]
    fn use_of_any_device_counts_and_sensors_dont() {
        let desktop = Desktop::new();
        desktop.plug_in("event1", "21"); // A lid.
        desktop.plug_in("event2", "9");
        fs::write(desktop.places.input_info.join("event2/device/properties"), "40\n").unwrap(); // A motion sensor.
        let mut devices = HashMap::new();
        let mut used = || touched(&mut devices, &desktop.places);
        assert!(used(), "the first look doesn't know");
        assert!(!used());

        desktop.press("event1");
        desktop.press("event2");
        assert!(!used(), "a lid and a motion sensor");

        desktop.press("event0");
        assert!(used());
        desktop.release("event0");
        assert!(!used());

        desktop.plug_in("event3", "17");
        assert!(used(), "a mouse plugged in");
        assert!(!used());
        fs::remove_file(desktop.places.input.join("event3")).unwrap();
        assert!(used(), "and taken away");
        assert!(!used());

        // One that can't be told or opened.
        desktop.plug_in("event4", "21");
        fs::remove_dir_all(desktop.places.input_info.join("event4")).unwrap();
        assert!(used() && !used());
        desktop.press("event4");
        assert!(used());
        fs::remove_file(desktop.places.input.join("event4")).unwrap();
        symlink("event0", desktop.places.input.join("event4")).unwrap();
        assert!(used() && used(), "it counts every time");

        fs::remove_dir_all(&desktop.places.input).unwrap();
        assert!(used() && used(), "a computer without devices");
    }
}
