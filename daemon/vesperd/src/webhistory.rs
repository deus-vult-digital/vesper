use chrono::{DateTime, Local, TimeZone, Utc};
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use tracing::debug;
use vesper_common::protocol::{WebDomainUsageDay, WebVisitRecord};

use crate::apps::open_owned;

const MAX_URL_LEN: usize = 240;
const MAX_TITLE_LEN: usize = 120;
/// Address, title, time in microseconds since 1970, and whether the page is still open (Chromium only;
/// the flag leaves out addresses that only redirected), newest first.
pub const CHROMIUM_VISITS: &str = "SELECT u.url, COALESCE(u.title, ''), v.visit_time - 11644473600000000 AS at,
    COALESCE(v.visit_duration, 0) = 0 AND v.transition & 0x20000000
    FROM visits v JOIN urls u ON u.id = v.url WHERE at >= ?1 ORDER BY at DESC LIMIT 250";
const FIREFOX_VISITS: &str = "SELECT p.url, COALESCE(p.title, ''), h.visit_date AS at, 0
    FROM moz_historyvisits h JOIN moz_places p ON p.id = h.place_id WHERE at >= ?1 ORDER BY at DESC LIMIT 250";
const MAX_DIRS: usize = 1000;
const MAX_DB_COPY_BYTES: u64 = 64 * 1024 * 1024;

/// Files read for one program, or for one browser's profiles.
pub const MAX_FILES: usize = 24;

/// Time to look at a child's files and programs. Any of them can be slow, so each gets a share.
#[derive(Clone, Copy)]
pub struct Budget {
    deadline: Instant,
}

impl Budget {
    pub fn new(secs: u64) -> Self {
        Budget { deadline: Instant::now() + Duration::from_secs(secs) }
    }

    pub fn in_time(&self) -> bool {
        Instant::now() < self.deadline
    }

    /// The part for the next of `waiting` things. What it does not use goes to the others.
    pub fn share(&self, waiting: usize) -> Budget {
        let left = self.deadline.saturating_duration_since(Instant::now());
        Budget { deadline: Instant::now() + (left / waiting.max(1) as u32).max(Duration::from_millis(50)).min(left) }
    }

    pub fn deadline(&self) -> Instant {
        self.deadline
    }
}

#[derive(Debug, Default)]
pub struct ScannedWebHistory {
    /// Whether any history could not be read.
    pub incomplete: bool,
    pub domains_today: Vec<WebDomainUsageDay>,
    pub recent_visits: Vec<WebVisitRecord>,
}

/// Scans standard Chromium-family and Firefox-family SQLite history databases inside `home_dir`
/// using safe temporary copies (never locking or modifying the live browser database).
pub fn scan_user_browser_history(home_dir: &Path, uid: u32, now_local: DateTime<Local>, budget: &Budget) -> ScannedWebHistory {
    let today_s = now_local.date_naive().format("%Y-%m-%d").to_string();
    let cutoff_utc = now_local.to_utc() - chrono::Duration::hours(24);
    let mut visits: Vec<WebVisitRecord> = Vec::new();
    let mut visits_by_domain_today: HashMap<String, u32> = HashMap::new();
    let mut latest_by_domain_today: HashMap<String, (DateTime<Utc>, String, String)> = HashMap::new();

    let mut roots: Vec<_> = discover_chromium_roots(home_dir).into_iter().map(|(browser, root)| (browser, root, "History", CHROMIUM_VISITS)).collect();
    roots.extend([
        ("Firefox", ".mozilla/firefox"),
        ("Zen", ".zen"),
        ("LibreWolf", ".librewolf"),
        ("Firefox", ".var/app/org.mozilla.firefox/.mozilla/firefox"),
    ].map(|(browser, dir)| (browser, home_dir.join(dir), "places.sqlite", FIREFOX_VISITS)));

    let mut incomplete = false;
    let mut files = Vec::new();
    let listing = budget.share(2);
    for (i, (browser, root, filename, sql)) in roots.iter().enumerate() {
        let time = listing.share(roots.len() - i);
        let mut found = find_profile_files(root, filename, &time);
        incomplete |= found.len() > MAX_FILES || !time.in_time();
        found.truncate(MAX_FILES);
        files.extend(found.into_iter().map(|path| (browser, path, sql)));
    }
    let count = files.len();
    for (i, (browser, path, sql)) in files.into_iter().enumerate() {
        let rows = read_history(&path, uid, cutoff_utc, &today_s, sql, &budget.share(count - i));
        incomplete |= rows.is_err() && !is_empty(&path);
        for (url_raw, title_raw, visited_at, _) in rows.unwrap_or_default() {
            ingest_row(
                browser,
                &url_raw,
                &title_raw,
                visited_at,
                &today_s,
                &mut visits,
                &mut visits_by_domain_today,
                &mut latest_by_domain_today,
            );
        }
    }

    visits.sort_by_key(|a| std::cmp::Reverse(a.visited_at));
    visits.dedup_by(|a, b| a.visited_at == b.visited_at && a.url == b.url);
    visits.truncate(80);

    let mut domains_today: Vec<WebDomainUsageDay> = visits_by_domain_today
        .into_iter()
        .map(|(domain, count)| {
            let (last_visited_at, last_url, last_title) = latest_by_domain_today
                .remove(&domain)
                .map_or((None, String::new(), String::new()), |(ts, u, t)| (Some(ts), u, t));
            WebDomainUsageDay {
                date: today_s.clone(),
                domain,
                visits: count,
                active_secs: 0,
                last_url,
                last_title,
                last_visited_at,
            }
        })
        .collect();
    domains_today.sort_by(|a, b| {
        b.visits
            .cmp(&a.visits)
            .then_with(|| a.domain.cmp(&b.domain))
    });
    domains_today.truncate(50);

    ScannedWebHistory { incomplete, domains_today, recent_visits: visits }
}

#[allow(clippy::too_many_arguments)]
fn ingest_row(
    browser: &str,
    url_raw: &str,
    title_raw: &str,
    visited_at: DateTime<Utc>,
    today_s: &str,
    visits: &mut Vec<WebVisitRecord>,
    visits_by_domain_today: &mut HashMap<String, u32>,
    latest_by_domain_today: &mut HashMap<String, (DateTime<Utc>, String, String)>,
) {
    let Some((domain, clean_url)) = normalize_url(url_raw) else {
        return;
    };
    let clean_title = sanitize_title(title_raw);
    let local_date = visited_at.with_timezone(&Local).date_naive().format("%Y-%m-%d").to_string();
    if local_date == today_s {
        *visits_by_domain_today.entry(domain.clone()).or_insert(0) += 1;
        latest_by_domain_today
            .entry(domain.clone())
            .and_modify(|cur| {
                if visited_at > cur.0 {
                    *cur = (visited_at, clean_url.clone(), clean_title.clone());
                }
            })
            .or_insert_with(|| (visited_at, clean_url.clone(), clean_title.clone()));
    }
    visits.push(WebVisitRecord {
        date: local_date,
        domain,
        url: clean_url,
        title: clean_title,
        browser: browser.to_string(),
        visited_at,
    });
}

fn discover_chromium_roots(home_dir: &Path) -> Vec<(&'static str, PathBuf)> {
    let mut roots = Vec::new();
    collect_brave_roots(&home_dir.join(".config/BraveSoftware"), &mut roots);
    collect_brave_roots(&home_dir.join("snap/brave/current/.config/BraveSoftware"), &mut roots);

    // Discover Flatpak Brave / Brave Origin installations (official or community app IDs).
    let flatpak_var = home_dir.join(".var/app");
    if let Ok(entries) = fs::read_dir(&flatpak_var) {
        let mut app_dirs: Vec<PathBuf> = entries
            .flatten()
            .take(MAX_DIRS)
            .filter(|e| e.file_type().is_ok_and(|ft| ft.is_dir()))
            .map(|e| e.path())
            .collect();
        app_dirs.sort();
        for app_dir in app_dirs {
            let brave_sw = app_dir.join("config/BraveSoftware");
            if brave_sw.is_dir() {
                collect_brave_roots(&brave_sw, &mut roots);
            }
        }
    }

    roots.extend([
        ("Chromium", home_dir.join(".config/chromium")),
        ("Chrome", home_dir.join(".config/google-chrome")),
        ("Chrome", home_dir.join(".config/google-chrome-beta")),
        ("Chrome", home_dir.join(".config/google-chrome-unstable")),
        ("Vivaldi", home_dir.join(".config/vivaldi")),
        ("Chromium", home_dir.join(".var/app/org.chromium.Chromium/config/chromium")),
        ("Chrome", home_dir.join(".var/app/com.google.Chrome/config/google-chrome")),
        ("Vivaldi", home_dir.join(".var/app/com.vivaldi.Vivaldi/config/vivaldi")),
    ]);
    roots
}

fn collect_brave_roots(brave_software_dir: &Path, out: &mut Vec<(&'static str, PathBuf)>) {
    let Ok(entries) = fs::read_dir(brave_software_dir) else {
        return;
    };
    let mut subdirs: Vec<(String, PathBuf)> = entries
        .flatten()
        .take(MAX_DIRS)
        .filter(|e| e.file_type().is_ok_and(|ft| ft.is_dir()))
        .filter_map(|e| Some((e.file_name().to_str()?.to_string(), e.path())))
        .collect();
    subdirs.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path) in subdirs {
        if name.starts_with("Brave-Origin") {
            out.push(("Brave Origin", path));
        } else if name.starts_with("Brave-Browser") {
            out.push(("Brave", path));
        }
    }
}

fn find_profile_files(root: &Path, filename: &str, budget: &Budget) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return found;
    };
    for entry in entries.flatten().take_while(|_| budget.in_time()) {
        if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        let p = entry.path().join(filename);
        if p.is_file() {
            found.push(p);
        }
    }
    // Newest first.
    found.sort_by_cached_key(|p| std::cmp::Reverse(fs::metadata(p).and_then(|m| m.modified()).ok()));
    found
}

pub(crate) fn copy_sqlite_snapshot(src: &Path, uid: u32, tag: &str) -> Result<PathBuf, String> {
    let copy = |src: File, dst: &Path| {
        let mut dst = File::options().write(true).create_new(true).mode(0o600).open(dst)?;
        std::io::copy(&mut src.take(MAX_DB_COPY_BYTES), &mut dst)
    };
    let file = open_owned(src, uid).map_err(|e| format!("open failed: {e}"))?;
    let meta = file.metadata().map_err(|e| format!("stat failed: {e}"))?;
    if meta.len() == 0 || meta.len() > MAX_DB_COPY_BYTES {
        return Err("history db empty or too large".to_string());
    }
    let tmp = std::env::temp_dir().join(format!("vesper-hist-{tag}.sqlite"));
    cleanup_snapshot(&tmp);
    copy(file, &tmp).map_err(|e| format!("copy failed: {e}"))?;
    // Copy WAL if present so uncommitted browser visits are included cleanly;
    // skip copying the live browser's -shm so SQLite rebuilds a consistent index on our temp copy.
    let wal_src = PathBuf::from(format!("{}-wal", src.display()));
    if let Ok(wal) = open_owned(&wal_src, uid) {
        let _ = copy(wal, &PathBuf::from(format!("{}-wal", tmp.display())));
    }
    Ok(tmp)
}

/// A browser that has just started has not written anything yet.
pub fn is_empty(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.len() == 0)
}

pub(crate) fn open_snapshot_connection(tmp: &Path, deadline: Instant) -> Result<Connection, rusqlite::Error> {
    let mut conn = Connection::open_with_flags(tmp, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .or_else(|_| Connection::open_with_flags(tmp, OpenFlags::SQLITE_OPEN_READ_ONLY))?;
    // The file is the child's, so its tables can be views that never finish or give huge values.
    conn.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH, 4 * 1024 * 1024)?;
    conn.progress_handler(10_000, Some(move || Instant::now() > deadline))?;
    Ok(conn)
}

pub(crate) fn cleanup_snapshot(tmp: &Path) {
    let _ = fs::remove_file(tmp);
    for ext in ["-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{ext}", tmp.display()));
    }
}

type VisitRow = (String, String, DateTime<Utc>, bool);

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    mtime: Option<SystemTime>,
    wal_len: Option<u64>,
    wal_mtime: Option<SystemTime>,
    day_key: String,
}

fn file_stamp(src: &Path, day_key: &str) -> Option<FileStamp> {
    let meta = fs::metadata(src).ok()?;
    let wal_path = PathBuf::from(format!("{}-wal", src.display()));
    let wal_meta = fs::metadata(&wal_path).ok();
    Some(FileStamp {
        len: meta.len(),
        mtime: meta.modified().ok(),
        wal_len: wal_meta.as_ref().map(|m| m.len()),
        wal_mtime: wal_meta.and_then(|m| m.modified().ok()),
        day_key: day_key.to_string(),
    })
}

type HistoryCache = HashMap<PathBuf, (FileStamp, Vec<VisitRow>)>;

fn history_cache() -> &'static Mutex<HistoryCache> {
    static CACHE: OnceLock<Mutex<HistoryCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn read_history(
    src: &Path,
    uid: u32,
    cutoff_utc: DateTime<Utc>,
    day_key: &str,
    sql: &str,
    budget: &Budget,
) -> Result<Vec<VisitRow>, String> {
    let stamp = file_stamp(src, day_key);
    if let Some(ref st) = stamp
        && let Ok(cache) = history_cache().lock()
        && let Some((cached_stamp, rows)) = cache.get(src)
        && cached_stamp == st
    {
        return Ok(rows.clone());
    }
    let tmp = copy_sqlite_snapshot(src, uid, &vesper_common::crypto::generate_random_hex(8))?;
    let res = (|| -> Result<Vec<VisitRow>, String> {
        let conn = open_snapshot_connection(&tmp, budget.deadline())
            .map_err(|e| format!("open history: {e}"))?;
        let mut stmt = conn.prepare(sql).map_err(|e| format!("prepare history query: {e}"))?;
        let rows = stmt
            .query_map([cutoff_utc.timestamp_micros()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, bool>(3)?)))
            .map_err(|e| format!("query history: {e}"))?;
        let mut out = Vec::new();
        for row in rows.flatten() {
            if let Some(dt) = Utc.timestamp_opt(row.2.div_euclid(1_000_000), 0).single() {
                out.push((row.0, row.1, dt, row.3));
            }
        }
        if budget.in_time() { Ok(out) } else { Err("took too long".to_string()) }
    })();
    cleanup_snapshot(&tmp);
    match &res {
        Ok(rows) => {
            if let Some(st) = stamp
                && let Ok(mut cache) = history_cache().lock()
            {
                if cache.len() >= 64 && !cache.contains_key(src) {
                    cache.clear();
                }
                cache.insert(src.to_path_buf(), (st, rows.clone()));
            }
        }
        Err(e) => debug!(path = %src.display(), error = %e, "skipped browser history db"),
    }
    res
}

/// Normalizes an HTTP(S) URL into `(domain, sanitized_url)`.
/// Ignores internal/local URLs and strips obvious auth/token query parameters.
pub fn normalize_url(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        ("https://", r)
    } else {
        let r = trimmed.strip_prefix("http://")?;
        ("http://", r)
    };
    let (authority, path_and_query) = match rest.find(['/', '?', '#']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
    if host.is_empty()
        || !host.contains('.')
        || host == "localhost"
        || host.ends_with(".local")
        || host.ends_with(".ts.net")
        || host.starts_with("127.")
        || host.starts_with("192.168.")
        || host.starts_with("10.")
    {
        return None;
    }
    let domain = host.strip_prefix("www.").unwrap_or(&host).to_string();
    if !domain.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') || !domain.contains('.') {
        return None;
    }

    // Strip fragment and redact sensitive query keys while keeping useful params (e.g. ?v=, ?q=).
    let no_frag = path_and_query.split('#').next().unwrap_or("");
    let clean_pq = if let Some((path, query)) = no_frag.split_once('?') {
        let kept: Vec<&str> = query
            .split('&')
            .filter(|kv| {
                let k = kv.split('=').next().unwrap_or("").to_ascii_lowercase();
                !k.is_empty()
                    && !matches!(
                        k.as_str(),
                        "token" | "access_token" | "id_token" | "auth" | "code" | "key" | "api_key"
                            | "secret" | "password" | "session" | "sig" | "signature" | "jwt"
                    )
                    && !k.contains("token")
                    && !k.contains("secret")
                    && !k.contains("passwd")
                    && !k.contains("password")
            })
            .take(4)
            .collect();
        if kept.is_empty() {
            path.to_string()
        } else {
            format!("{path}?{}", kept.join("&"))
        }
    } else {
        no_frag.to_string()
    };

    let mut clean = format!("{scheme}{host}{clean_pq}");
    if clean.chars().count() > MAX_URL_LEN {
        clean = clean.chars().take(MAX_URL_LEN).collect();
    }
    Some((domain, clean))
}

fn sanitize_title(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE_LEN)
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> u32 {
        unsafe { libc::getuid() }
    }

    /// Seconds between 1601, where Chromium starts counting, and 1970.
    const CHROME_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;

    #[test]
    fn an_endless_browser_database_does_not_stall_vesperd() {
        let dir = tempfile::tempdir().unwrap();
        let endless = "WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r)";
        let (chromium, firefox) = (dir.path().join("History"), dir.path().join("places.sqlite"));
        Connection::open(&chromium).unwrap().execute_batch(&format!(
            "CREATE TABLE urls (id, url, title); INSERT INTO urls VALUES (1, 'https://example.com', '');
             CREATE VIEW visits AS {endless} SELECT 1 AS url, n AS visit_time, 0 AS visit_duration, 0 AS transition FROM r;"
        )).unwrap();
        Connection::open(&firefox).unwrap().execute_batch(&format!(
            "CREATE TABLE moz_places (id, url, title); INSERT INTO moz_places VALUES (1, 'https://example.com', '');
             CREATE VIEW moz_historyvisits AS {endless} SELECT 1 AS place_id, n AS visit_date FROM r;"
        )).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(read_history(&chromium, me(), Utc::now(), "day", CHROMIUM_VISITS, &Budget::new(1)).map_or(0, |rows| rows.len()));
            let _ = tx.send(read_history(&firefox, me(), Utc::now(), "day", FIREFOX_VISITS, &Budget::new(1)).map_or(0, |rows| rows.len()));
        });
        for browser in ["chromium", "firefox"] {
            assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(6)).expect(browser), 0, "{browser}");
        }
    }

    #[test]
    fn only_the_childs_own_files_are_read() {
        let home = tempfile::tempdir().unwrap();
        let now = Local::now();
        let unix_us = now.timestamp() * 1_000_000;
        let chrome_us = unix_us + CHROME_EPOCH_OFFSET_SECS * 1_000_000;
        let (chromium, firefox) = (home.path().join("chromium.db"), home.path().join("firefox.db"));
        Connection::open(&chromium).unwrap().execute_batch(&format!(
            "CREATE TABLE urls (id, url, title); INSERT INTO urls VALUES (1, 'https://example.com', '');
             CREATE TABLE visits (url, visit_time, visit_duration, transition); INSERT INTO visits VALUES (1, {chrome_us}, 0, 0);"
        )).unwrap();
        Connection::open(&firefox).unwrap().execute_batch(&format!(
            "CREATE TABLE moz_places (id, url, title); INSERT INTO moz_places VALUES (1, 'https://example.org', '');
             CREATE TABLE moz_historyvisits (place_id, visit_date); INSERT INTO moz_historyvisits VALUES (1, {unix_us});"
        )).unwrap();
        for (file, link) in [(&chromium, ".config/chromium/Default/History"), (&firefox, ".mozilla/firefox/kid.default/places.sqlite")] {
            let link = home.path().join(link);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(file, link).unwrap();
        }
        assert!(scan_user_browser_history(home.path(), me() + 1, now, &Budget::new(3)).recent_visits.is_empty());
        assert_eq!(scan_user_browser_history(home.path(), me(), now, &Budget::new(3)).recent_visits.len(), 2);

        // The same goes for the file with the newest visits, which is found by its name.
        for db in [&chromium, &firefox] {
            let snapshot = || {
                let tmp = copy_sqlite_snapshot(db, me(), "test-owner").unwrap();
                let wal = PathBuf::from(format!("{}-wal", tmp.display())).exists();
                cleanup_snapshot(&tmp);
                wal
            };
            let wal = PathBuf::from(format!("{}-wal", db.display()));
            fs::write(&wal, "").unwrap();
            assert!(snapshot());
            fs::remove_file(&wal).unwrap();
            // A file of another user that this one can open.
            std::os::unix::fs::symlink("/etc/passwd", &wal).unwrap();
            assert_eq!(snapshot(), me() == 0);
        }
    }

    #[test]
    fn normalizes_urls_and_strips_sensitive_tokens() {
        let (d, u) = normalize_url("https://www.youtube.com/watch?v=abc123&token=secret99#t=10").unwrap();
        assert_eq!(d, "youtube.com");
        assert_eq!(u, "https://www.youtube.com/watch?v=abc123");

        assert!(normalize_url("chrome://settings").is_none());
        assert!(normalize_url("http://127.0.0.1:8480/").is_none());
        assert!(normalize_url("https://host.example.ts.net:8443/").is_none());

        // Multi-byte UTF-8 characters near the 240-char cap must truncate cleanly without panicking.
        let long_utf8 = format!("https://en.wikipedia.org/wiki/{}", "日本語テスト".repeat(60));
        let (d_u, u_u) = normalize_url(&long_utf8).unwrap();
        assert_eq!(d_u, "en.wikipedia.org");
        assert_eq!(u_u.chars().count(), MAX_URL_LEN);
    }

    #[test]
    fn reads_chromium_and_firefox_sqlite_histories() {
        let tmp_home = tempfile::tempdir().unwrap();
        let brave_dir = tmp_home.path().join(".config/BraveSoftware/Brave-Browser/Default");
        fs::create_dir_all(&brave_dir).unwrap();
        let hist_db = brave_dir.join("History");
        let conn = Connection::open(&hist_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE urls (id INTEGER PRIMARY KEY, url TEXT, title TEXT);
             CREATE TABLE visits (id INTEGER PRIMARY KEY, url INTEGER, visit_time INTEGER, visit_duration INTEGER, transition INTEGER);",
        )
        .unwrap();
        let now_local = Local::now();
        let chrome_now_us = (now_local.to_utc().timestamp() + CHROME_EPOCH_OFFSET_SECS) * 1_000_000;
        conn.execute("INSERT INTO urls VALUES (1, 'https://www.youtube.com/watch?v=xyz', 'Cool Video')", []).unwrap();
        conn.execute("INSERT INTO visits VALUES (1, 1, ?1, ?2, 0)", rusqlite::params![chrome_now_us, 120_000_000i64]).unwrap();

        let scanned = scan_user_browser_history(tmp_home.path(), me(), now_local, &Budget::new(3));
        assert_eq!(scanned.domains_today.len(), 1);
        assert_eq!(scanned.domains_today[0].domain, "youtube.com");
        assert_eq!(scanned.recent_visits.len(), 1);
        assert_eq!(scanned.recent_visits[0].title, "Cool Video");
        assert_eq!(scanned.recent_visits[0].browser, "Brave");
    }

    #[test]
    fn reads_brave_origin_native_flatpak_and_live_wal_histories() {
        let tmp_home = tempfile::tempdir().unwrap();
        let now_local = Local::now();
        let chrome_now_us = (now_local.to_utc().timestamp() + CHROME_EPOCH_OFFSET_SECS) * 1_000_000;

        let create_history_db = |dir: &Path, url: &str, title: &str, offset_secs: i64, wal_mode: bool| -> Connection {
            fs::create_dir_all(dir).unwrap();
            let conn = Connection::open(dir.join("History")).unwrap();
            if wal_mode {
                conn.pragma_update(None, "journal_mode", "WAL").unwrap();
                conn.pragma_update(None, "wal_autocheckpoint", 0i64).unwrap();
            }
            conn.execute_batch(
                "CREATE TABLE urls (id INTEGER PRIMARY KEY, url TEXT, title TEXT);
                 CREATE TABLE visits (id INTEGER PRIMARY KEY, url INTEGER, visit_time INTEGER, visit_duration INTEGER, transition INTEGER);",
            )
            .unwrap();
            conn.execute("INSERT INTO urls VALUES (1, ?1, ?2)", rusqlite::params![url, title]).unwrap();
            conn.execute(
                "INSERT INTO visits VALUES (1, 1, ?1, ?2, 0)",
                rusqlite::params![chrome_now_us - offset_secs * 1_000_000, 90_000_000i64],
            )
            .unwrap();
            conn
        };

        // Native Brave Origin with an open live WAL connection (uncheckpointed visits in History-wal).
        let _native_conn = create_history_db(
            &tmp_home.path().join(".config/BraveSoftware/Brave-Origin/Default"),
            "https://www.khanacademy.org/math/algebra",
            "Algebra",
            10,
            true,
        );
        // Native Brave Origin Beta secondary profile.
        let _beta_conn = create_history_db(
            &tmp_home.path().join(".config/BraveSoftware/Brave-Origin-Beta/Profile 1"),
            "https://scratch.mit.edu/projects/123",
            "Scratch Project",
            20,
            false,
        );
        // Flatpak Brave Origin.
        let _flatpak_conn = create_history_db(
            &tmp_home.path().join(".var/app/com.brave.Origin/config/BraveSoftware/Brave-Origin/Default"),
            "https://en.wikipedia.org/wiki/Linux",
            "Linux - Wikipedia",
            30,
            false,
        );

        let scanned = scan_user_browser_history(tmp_home.path(), me(), now_local, &Budget::new(3));
        let urls: Vec<&str> = scanned.recent_visits.iter().map(|v| v.url.as_str()).collect();
        assert_eq!(urls.len(), 3, "expected all 3 Brave Origin visits, got {urls:?}");
        assert!(urls.contains(&"https://www.khanacademy.org/math/algebra"));
        assert!(urls.contains(&"https://scratch.mit.edu/projects/123"));
        assert!(urls.contains(&"https://en.wikipedia.org/wiki/Linux"));
        assert!(scanned.recent_visits.iter().all(|v| v.browser == "Brave Origin"));
        assert_eq!(scanned.domains_today.len(), 3);
    }

    #[test]
    fn one_website_is_counted_across_browsers_with_its_newest_page() {
        let home = tempfile::tempdir().unwrap();
        // Noon, so that visits a few minutes earlier are on the same day.
        let now = Local.with_ymd_and_hms(2026, 3, 10, 12, 0, 0).unwrap();
        let at = |mins: i64| (now.timestamp() - mins * 60) * 1_000_000;
        let chrome = |mins: i64| at(mins) + CHROME_EPOCH_OFFSET_SECS * 1_000_000;
        let (chromium, firefox) = (home.path().join(".config/chromium/Default"), home.path().join(".mozilla/firefox/kid.default"));
        fs::create_dir_all(&chromium).unwrap();
        fs::create_dir_all(&firefox).unwrap();
        Connection::open(chromium.join("History")).unwrap().execute_batch(&format!(
            "CREATE TABLE urls (id, url, title);
             INSERT INTO urls VALUES (1, 'https://example.com/old', 'Old'), (2, 'https://b.example.org/', 'B'), (3, 'https://a.example.org/', 'A');
             CREATE TABLE visits (url, visit_time, visit_duration, transition);
             INSERT INTO visits VALUES (1, {}, 0, 0), (2, {}, 0, 0), (3, {}, 0, 0), (1, {}, 0, 0);",
            chrome(30), chrome(5), chrome(6), chrome(13 * 60)
        )).unwrap();
        Connection::open(firefox.join("places.sqlite")).unwrap().execute_batch(&format!(
            "CREATE TABLE moz_places (id, url, title);
             INSERT INTO moz_places VALUES (1, 'https://www.example.com/new', 'New'), (2, 'https://example.com/older', NULL);
             CREATE TABLE moz_historyvisits (place_id, visit_date);
             INSERT INTO moz_historyvisits VALUES (1, {}), (2, {}), (1, {});",
            at(10), at(40), at(25 * 60)
        )).unwrap();

        let scanned = scan_user_browser_history(home.path(), me(), now, &Budget::new(3));
        assert!(!scanned.incomplete);
        let days: Vec<_> = scanned.domains_today.iter()
            .map(|d| (d.domain.as_str(), d.visits, d.last_url.as_str(), d.last_title.as_str(), d.last_visited_at.map(|t| t.timestamp_micros())))
            .collect();
        // Last night's visit is not part of today, and equal counts go by name.
        assert_eq!(days, [
            ("example.com", 3, "https://www.example.com/new", "New", Some(at(10))),
            ("a.example.org", 1, "https://a.example.org/", "A", Some(at(6))),
            ("b.example.org", 1, "https://b.example.org/", "B", Some(at(5))),
        ]);
        let recent: Vec<_> = scanned.recent_visits.iter().map(|v| (v.browser.as_str(), v.date.as_str(), v.url.as_str())).collect();
        assert_eq!(recent, [
            ("Chromium", "2026-03-10", "https://b.example.org/"),
            ("Chromium", "2026-03-10", "https://a.example.org/"),
            ("Firefox", "2026-03-10", "https://www.example.com/new"),
            ("Chromium", "2026-03-10", "https://example.com/old"),
            ("Firefox", "2026-03-10", "https://example.com/older"),
            ("Chromium", "2026-03-09", "https://example.com/old"),
        ]);
    }
}
