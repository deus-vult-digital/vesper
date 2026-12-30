//! Which websites are in use right now, from what browsers already keep on disk and the desktop's media
//! controls. Private windows are in neither. Nothing read here is stored except seconds per website.
//!
//! The child owns all of it and can make any part slow or endless, so this runs on its own thread. The
//! checks that enforce limits only pick up its result.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, TimeDelta, Utc};
use serde::Deserialize;
use serde_json::Value;
use vesper_common::protocol::WebFilterPolicy;

use crate::apps::open_owned;
use crate::webfilter::blocks;
use crate::webhistory::{Budget, CHROMIUM_VISITS, MAX_FILES, ScannedWebHistory, is_empty, normalize_url, read_history, scan_user_browser_history};

const MAX_SESSION_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PLAYERS: usize = 8;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_UNFINISHED: usize = 4;

/// What to look at for one child.
pub struct Look {
    pub uid: u32,
    /// The child's running programs, browsers among them. The first ones are looked at first.
    pub pids: Vec<u32>,
    /// Pauses what plays on the websites this blocks.
    pub pause: Option<WebFilterPolicy>,
    /// Also reads the browsing history in this home folder.
    pub history_in: Option<PathBuf>,
}

pub struct Seen {
    /// The websites the child is on or playing.
    pub in_use: BTreeSet<String>,
    /// Whether some of it could not be read, so a website may be missing.
    pub incomplete: bool,
    pub history: Option<ScannedWebHistory>,
}

impl Look {
    /// Takes 9 seconds at most, apart from the last file it reads.
    pub fn run(self) -> Seen {
        let uid = self.uid;
        let mut incomplete = false;

        let (time, count) = (Budget::new(1), self.pids.len());
        let mut found = Vec::new();
        for (i, pid) in self.pids.into_iter().enumerate() {
            let (files, all) = browser_files(pid, &time.share(count - i));
            incomplete |= !all;
            if !files.is_empty() {
                found.push((pid, files));
            }
        }

        let (time, count) = (Budget::new(2), found.len());
        let mut browsers = Vec::new();
        for (i, (pid, files)) in found.into_iter().enumerate() {
            let mut sites = OpenSites::default();
            incomplete |= !sites.add_browser(uid, pid, &files, &time.share(count - i));
            browsers.push((pid, sites));
        }

        let mut in_use: BTreeSet<String> = browsers.iter().flat_map(|(_, s)| s.current.iter().cloned()).collect();
        if browsers.iter().any(|(_, s)| !s.known.is_empty()) {
            let (players, all) = playing(uid, &browsers.iter().map(|(pid, _)| *pid).collect(), &Budget::new(2));
            incomplete |= !all;
            let mut to_pause = Vec::new();
            for player in &players {
                // The browser that plays it knows best. A Flatpak browser's player has another process.
                let (own, others): (Vec<_>, Vec<_>) = browsers.iter().partition(|(pid, _)| *pid == player.pid);
                let Some(site) = own.into_iter().chain(others).find_map(|(_, sites)| player.site(sites)) else { continue };
                in_use.insert(site.to_string());
                // Browsers apply a block only to the next page, so a video that is already open would play on.
                if self.pause.as_ref().is_some_and(|p| blocks(p, site)) {
                    to_pause.push(player);
                }
            }
            let time = Budget::new(1);
            for (i, player) in to_pause.iter().enumerate() {
                player.pause(uid, &time.share(to_pause.len() - i));
            }
        }
        let history = self.history_in.map(|home| scan_user_browser_history(&home, uid, Local::now(), &Budget::new(3)));
        incomplete |= history.as_ref().is_some_and(|h| h.incomplete);
        Seen { in_use, incomplete, history }
    }
}

/// The parts of Firefox's session file that are used.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Session {
    windows: Vec<Window>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Window {
    selected: usize,
    tabs: Vec<Tab>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Tab {
    index: usize,
    entries: Vec<Entry>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Entry {
    url: String,
    title: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct OpenSites {
    /// The website each browser window or profile is on.
    current: Vec<String>,
    /// Every website this browser has open or visited since it started, with page titles, newest first.
    known: Vec<(String, String)>,
}

/// A media player on the child's session bus that is playing.
#[derive(Debug)]
struct Player {
    bus_name: String,
    pid: u32,
    title: String,
    url: String,
}

impl Player {
    /// The website this player belongs to. Firefox gives its address. Chromium gives only a title, which is
    /// part of the page's title.
    fn site<'a>(&self, sites: &'a OpenSites) -> Option<&'a str> {
        let address = normalize_url(&self.url);
        let words = |title: &str| title.split_whitespace().collect::<Vec<_>>().join(" ");
        let playing = words(&self.title);
        sites.known.iter().find(|(domain, title)| match &address {
            Some((d, _)) => d == domain,
            None => !playing.is_empty() && words(title).contains(&playing),
        }).map(|(domain, _)| domain.as_str())
    }

    fn pause(&self, uid: u32, budget: &Budget) {
        busctl(uid, budget, &["call", &self.bus_name, "/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2.Player", "Pause"]);
    }
}

impl OpenSites {
    /// Adds the websites in the files that the browser running as `pid` has open. Says whether it read them all.
    fn add_browser(&mut self, uid: u32, pid: u32, files: &BTreeSet<PathBuf>, budget: &Budget) -> bool {
        let proc_dir = Path::new("/proc").join(pid.to_string());
        let Some(started) = started_at(&proc_dir) else { return true };
        let mut all = true;
        for file in files {
            // Through /proc/<pid>/root, because a Flatpak browser sees its own folders.
            let path = proc_dir.join("root").join(file.strip_prefix("/").unwrap_or(file));
            all &= budget.in_time() && if file.ends_with("History") {
                self.add_chromium(&path, uid, started, budget)
            } else {
                match read(&path.with_file_name("sessionstore-backups/recovery.jsonlz4"), uid) {
                    Ok(data) => self.add_firefox(&data),
                    // Firefox writes it shortly after it starts.
                    Err(e) => e.kind() == std::io::ErrorKind::NotFound,
                }
            };
        }
        all
    }

    /// Chromium fills in how long a visit took when its page is left or closed, so the newest visit without
    /// that is the page the child opened last. Visits from before the browser started ended in a crash.
    fn add_chromium(&mut self, history: &Path, uid: u32, started: DateTime<Utc>, budget: &Budget) -> bool {
        let Ok(visits) = read_history(history, uid, started, "", CHROMIUM_VISITS, budget) else { return is_empty(history) };
        let visits: Vec<_> = visits.into_iter().filter_map(|(url, title, _, open)| Some((normalize_url(&url)?.0, title, open))).collect();
        self.current.extend(visits.iter().find(|v| v.2).map(|v| v.0.clone()));
        self.known.extend(visits.into_iter().map(|(domain, title, _)| (domain, title)));
        true
    }

    /// Firefox's list of open tabs: `mozLz40\0`, the full size, then LZ4-compressed JSON.
    fn add_firefox(&mut self, data: &[u8]) -> bool {
        let Some(body) = data.strip_prefix(b"mozLz40\0") else { return false };
        if body.first_chunk().is_none_or(|size| u64::from(u32::from_le_bytes(*size)) > MAX_SESSION_BYTES) {
            return false;
        }
        let Some(session) = lz4_flex::block::decompress_size_prepended(body).ok().and_then(|j| serde_json::from_slice::<Session>(&j).ok()) else { return false };
        for window in session.windows {
            // Both positions count from 1.
            for (tab, position) in window.tabs.into_iter().zip(1..) {
                let Some(entry) = tab.entries.into_iter().nth(tab.index.saturating_sub(1)) else { continue };
                let Some((domain, _)) = normalize_url(&entry.url) else { continue };
                if window.selected == position {
                    self.current.push(domain.clone());
                }
                self.known.push((domain, entry.title));
            }
        }
        true
    }
}

/// The history files that a program has open, and whether that is all of them. A browser keeps its history
/// open for as long as it runs, so this finds every profile and folder.
fn browser_files(pid: u32, budget: &Budget) -> (BTreeSet<PathBuf>, bool) {
    let mut files = BTreeSet::new();
    let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd")) else { return (files, true) };
    for fd in fds.flatten() {
        if files.len() > MAX_FILES || !budget.in_time() {
            files.pop_last();
            return (files, false);
        }
        files.extend(fs::read_link(fd.path()).ok().filter(|f| f.ends_with("History") || f.ends_with("places.sqlite")));
    }
    (files, true)
}

/// When a process started, from its start in clock ticks after boot and the time since boot.
fn started_at(proc_dir: &Path) -> Option<DateTime<Utc>> {
    let stat = fs::read_to_string(proc_dir.join("stat")).ok()?;
    let start: f64 = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()?;
    let uptime: f64 = fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse().ok()?;
    // SAFETY: sysconf only reads a constant.
    let ticks_per_sec = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    Some(Utc::now() - TimeDelta::milliseconds(((uptime - start / ticks_per_sec) * 1000.0) as i64))
}

fn read(path: &Path, uid: u32) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    open_owned(path, uid)?.take(MAX_SESSION_BYTES).read_to_end(&mut out)?;
    Ok(out)
}

/// What is playing for this child, from the controls that media keys use, and whether every player answered.
fn playing(uid: u32, browsers: &BTreeSet<u32>, budget: &Budget) -> (Vec<Player>, bool) {
    let Some(names) = busctl(uid, &budget.share(2), &["list"]) else { return (Vec::new(), false) };
    let (names, mut all) = players_to_ask(&names, browsers);
    let mut out = Vec::new();
    for (i, (name, pid)) in names.iter().enumerate() {
        match busctl(uid, &budget.share(names.len() - i), &["get-property", name, "/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2.Player", "PlaybackStatus", "Metadata"]) {
            Some(properties) => out.extend(player(name, *pid, &properties)),
            None => all = false,
        }
    }
    (out, all)
}

/// The players to ask, with their programs, and whether that is all of them. Browsers go first, and every
/// program's first player goes before any program's second.
fn players_to_ask(names: &[u8], browsers: &BTreeSet<u32>) -> (Vec<(String, u32)>, bool) {
    let names: Vec<Value> = serde_json::from_slice(names).unwrap_or_default();
    let mut seen: HashMap<u32, usize> = HashMap::new();
    let mut players: Vec<_> = names.iter().filter_map(|n| {
        let name = n["name"].as_str().filter(|n| n.starts_with("org.mpris.MediaPlayer2."))?;
        let pid = u32::try_from(n["pid"].as_u64()?).ok()?;
        let nth = seen.entry(pid).and_modify(|n| *n += 1).or_default();
        Some(((!browsers.contains(&pid), *nth), (name.to_string(), pid)))
    }).collect();
    players.sort_by_key(|(order, _)| *order);
    let all = players.len() <= MAX_PLAYERS;
    (players.into_iter().take(MAX_PLAYERS).map(|(_, p)| p).collect(), all)
}

fn player(name: &str, pid: u32, properties: &[u8]) -> Option<Player> {
    let mut lines = properties.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice::<Value>(l).ok());
    if lines.next()?["data"] != "Playing" {
        return None;
    }
    let about = lines.next()?;
    let text = |key: &str| about["data"][key]["data"].as_str().unwrap_or_default().to_string();
    Some(Player { bus_name: name.to_string(), pid, title: text("xesam:title"), url: text("xesam:url") })
}

/// Runs busctl as the child, on the child's session bus. An error gives no output, and giving up gives `None`.
fn busctl(uid: u32, budget: &Budget, args: &[&str]) -> Option<Vec<u8>> {
    // setpriv starts as root and then becomes the child, so the child cannot hold up the start.
    let mut command = Command::new("setpriv");
    command.args([format!("--reuid={uid}"), format!("--regid={uid}")])
        .args(["--clear-groups", "busctl", "--user", "--json=short"]).args(args)
        .env_clear().env("PATH", "/usr/bin:/bin").env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path=/run/user/{uid}/bus"));
    run(uid, command, budget.deadline())
}

/// Runs a program that the child can stop, trace or keep the output of, and gives up at `deadline`.
fn run(uid: u32, mut command: Command, deadline: Instant) -> Option<Vec<u8>> {
    // Programs that were killed but did not end yet. Waiting for them could take forever.
    static UNFINISHED: Mutex<Vec<(u32, Child)>> = Mutex::new(Vec::new());
    let mut unfinished = UNFINISHED.lock().expect("unfinished lock");
    unfinished.retain_mut(|(_, c)| matches!(c.try_wait(), Ok(None)));
    if unfinished.iter().filter(|(u, _)| *u == uid).count() >= MAX_UNFINISHED {
        return None;
    }
    drop(unfinished);

    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    // SAFETY: fcntl on a descriptor this function owns.
    unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
    let mut out = Vec::new();
    loop {
        // Checked before reading, so that nothing written before the end is missed.
        let ended = child.try_wait().ok().flatten();
        let _ = (&mut stdout).take((MAX_OUTPUT_BYTES + 1 - out.len()) as u64).read_to_end(&mut out);
        let too_much = out.len() > MAX_OUTPUT_BYTES;
        if let Some(status) = ended {
            if !status.success() {
                out.clear();
            }
            return (out.len() <= MAX_OUTPUT_BYTES).then_some(out);
        }
        if too_much || Instant::now() >= deadline {
            let _ = child.kill();
            UNFINISHED.lock().expect("unfinished lock").push((uid, child));
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(sites: &[(&str, &str)]) -> Vec<(String, String)> {
        sites.iter().map(|(d, t)| (d.to_string(), t.to_string())).collect()
    }

    #[test]
    fn a_program_that_never_finishes_is_given_up_on() {
        let sh = |script: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            let started = Instant::now();
            (run(7, command, started + Duration::from_secs(1)), started.elapsed() < Duration::from_secs(4))
        };
        assert_eq!(sh("echo hello"), (Some(b"hello\n".to_vec()), true));
        assert_eq!(sh("kill -STOP $$"), (None, true));
        assert_eq!(sh("yes"), (None, true));
        assert_eq!(sh("echo hello; exit 1"), (Some(Vec::new()), true));
        // Something else that holds the output open does not matter.
        assert_eq!(sh("sleep 20 & echo hello"), (Some(b"hello\n".to_vec()), true));
    }

    #[test]
    fn a_firefox_session_gives_the_page_of_each_tab_and_the_selected_one() {
        let session = serde_json::json!({ "windows": [{ "selected": 2, "tabs": [
            { "index": 1, "entries": [{ "url": "https://a.com/", "title": "A" }] },
            { "index": 2, "entries": [{ "url": "https://a.com/", "title": "Old" }, { "url": "https://www.b.com/watch?v=1", "title": "B" }] },
            { "index": 1, "entries": [{ "url": "about:newtab" }] },
        ] }] });
        let mut sites = OpenSites::default();
        assert!(sites.add_firefox(&[&b"mozLz40\0"[..], &lz4_flex::block::compress_prepend_size(session.to_string().as_bytes())].concat()));
        assert!(!sites.add_firefox(b"mozLz40\0\xff\xff\xff\xff0"));
        assert_eq!(sites, OpenSites { current: vec!["b.com".into()], known: known(&[("a.com", "A"), ("b.com", "B")]) });
    }

    /// A program that keeps `count` history files open, each with one open page.
    fn browser(dir: &Path, count: usize, url: &str) -> Child {
        let files: Vec<_> = (0..count).map(|i| {
            let file = dir.join(i.to_string()).join("History");
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            let at = (Utc::now() + TimeDelta::seconds(60)).timestamp_micros() + 11_644_473_600_000_000;
            rusqlite::Connection::open(&file).unwrap().execute_batch(&format!(
                "CREATE TABLE urls (id, url, title); INSERT INTO urls VALUES (1, '{url}', 'Page');
                 CREATE TABLE visits (url, visit_time, visit_duration, transition); INSERT INTO visits VALUES (1, {at}, 0, 536870912);"
            )).unwrap();
            file
        }).collect();
        let program = Command::new("tail").arg("-f").args(files).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        while browser_files(program.id(), &Budget::new(1)).0.len() < count.min(MAX_FILES) {
            std::thread::sleep(Duration::from_millis(10));
        }
        program
    }

    #[test]
    fn every_program_gets_its_own_share_of_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut programs = [browser(&dir.path().join("a"), 60, "https://first.example.com/"), browser(&dir.path().join("b"), 1, "https://www.youtube.com/watch?v=1")];
        let look = |pids: Vec<u32>| Look { uid: unsafe { libc::getuid() }, pids, pause: None, history_in: None }.run();
        let both = look(programs.iter().map(Child::id).collect());
        let one = look(vec![programs[1].id()]);
        programs.iter_mut().for_each(|p| { p.kill().unwrap(); p.wait().unwrap(); });
        assert!(both.in_use.contains("youtube.com"), "{:?}", both.in_use);
        assert!(both.incomplete);
        assert!(one.in_use.contains("youtube.com"));
    }

    #[test]
    fn a_browsers_player_is_asked_before_many_others() {
        let mut names: Vec<_> = (0..20).map(|i| serde_json::json!({ "name": format!("org.mpris.MediaPlayer2.first{i}"), "pid": 10 })).collect();
        names.push(serde_json::json!({ "name": "org.mpris.MediaPlayer2.other", "pid": 11 }));
        names.push(serde_json::json!({ "name": "org.mpris.MediaPlayer2.not-running", "pid": null }));
        names.push(serde_json::json!({ "name": "org.mpris.MediaPlayer2.browser", "pid": 12 }));
        let (ask, all) = players_to_ask(&serde_json::to_vec(&names).unwrap(), &BTreeSet::from([12]));
        assert_eq!(ask[0], ("org.mpris.MediaPlayer2.browser".to_string(), 12));
        assert!(ask.iter().any(|(_, pid)| *pid == 11) && ask.len() == MAX_PLAYERS && !all);
        assert!(players_to_ask(&serde_json::to_vec(&names[20..]).unwrap(), &BTreeSet::new()).1);
    }

    #[test]
    fn a_playing_video_is_matched_to_its_website() {
        let sites = OpenSites { current: Vec::new(), known: known(&[("youtube.com", "(3) Trains - YouTube"), ("school.example.com", "Trains"), ("vimeo.com", "Boats"), ("cartoons.example.com", "Snow| Winter TV - Cartoons")]) };
        let read = |status: &str, about: Value| player("p", 1, format!("{}\n{}\n", serde_json::json!({ "data": status }), serde_json::json!({ "data": about })).as_bytes());
        let text = |s: &str| serde_json::json!({ "type": "s", "data": s });
        let on = |about| read("Playing", about).unwrap().site(&sites).map(str::to_string);
        assert_eq!(on(serde_json::json!({ "xesam:title": text("Boats") })).as_deref(), Some("vimeo.com"));
        assert_eq!(on(serde_json::json!({ "xesam:title": text("Trains") })).as_deref(), Some("youtube.com"));
        // Chromium shortens repeated spaces in a page's title, but not in its player's.
        assert_eq!(on(serde_json::json!({ "xesam:title": text("Snow|  Winter TV") })).as_deref(), Some("cartoons.example.com"));
        assert_eq!(on(serde_json::json!({ "xesam:title": text("SnowWinter") })), None);
        assert_eq!(on(serde_json::json!({ "xesam:title": text("  ") })), None);
        assert_eq!(on(serde_json::json!({ "xesam:title": text("Trains"), "xesam:url": text("https://school.example.com/film") })).as_deref(), Some("school.example.com"));
        // A private window's page is not among them, so it is never recorded.
        assert_eq!(on(serde_json::json!({ "xesam:title": text(""), "xesam:url": text("https://hidden.example.com/") })), None);
        assert_eq!(on(serde_json::json!({ "xesam:title": text("") })), None);
        assert!(read("Paused", serde_json::json!({})).is_none());
    }
}
