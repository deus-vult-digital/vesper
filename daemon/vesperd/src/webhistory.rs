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

/// Chrome/Brave/Chromium epoch offset: seconds between 1601-01-01 and 1970-01-01.
const CHROME_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;
const MAX_URL_LEN: usize = 240;
const MAX_TITLE_LEN: usize = 120;
const MAX_SINGLE_VISIT_SECS: u64 = 30 * 60;
const FIREFOX_SESSION_GAP_SECS: u64 = 15 * 60;
const FALLBACK_VISIT_SECS: u64 = 30;
const MAX_DB_COPY_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct ScannedWebHistory {
    pub domains_today: Vec<WebDomainUsageDay>,
    pub recent_visits: Vec<WebVisitRecord>,
}

/// Scans standard Chromium-family and Firefox-family SQLite history databases inside `home_dir`
/// using safe temporary copies (never locking or modifying the live browser database).
pub fn scan_user_browser_history(home_dir: &Path, uid: u32, now_local: DateTime<Local>) -> ScannedWebHistory {
    let today_s = now_local.date_naive().format("%Y-%m-%d").to_string();
    let cutoff_utc = now_local.to_utc() - chrono::Duration::hours(24);
    let mut visits: Vec<WebVisitRecord> = Vec::new();
    let mut duration_by_domain_today: HashMap<String, u64> = HashMap::new();
    let mut visits_by_domain_today: HashMap<String, u32> = HashMap::new();
    let mut latest_by_domain_today: HashMap<String, (DateTime<Utc>, String, String)> = HashMap::new();

    let chromium_roots = discover_chromium_roots(home_dir);

    let mut idx = 0usize;
    for (browser, root) in &chromium_roots {
        for hist_path in find_profile_files(root, "History") {
            idx += 1;
            if let Ok(rows) = read_chromium_history(&hist_path, uid, idx, cutoff_utc, &today_s) {
                for (url_raw, title_raw, visited_at, visit_secs) in rows {
                    ingest_row(
                        browser,
                        &url_raw,
                        &title_raw,
                        visited_at,
                        (visit_secs > 0).then_some(visit_secs),
                        &today_s,
                        &mut visits,
                        &mut duration_by_domain_today,
                        &mut visits_by_domain_today,
                        &mut latest_by_domain_today,
                    );
                }
            }
        }
    }

    let firefox_roots = [
        ("Firefox", home_dir.join(".mozilla/firefox")),
        ("Zen", home_dir.join(".zen")),
        ("LibreWolf", home_dir.join(".librewolf")),
        ("Firefox", home_dir.join(".var/app/org.mozilla.firefox/.mozilla/firefox")),
    ];
    let now_utc = now_local.to_utc();
    for (browser, root) in &firefox_roots {
        for places_path in find_profile_files(root, "places.sqlite") {
            idx += 1;
            if let Ok(rows) = read_firefox_history(&places_path, uid, idx, cutoff_utc, &today_s) {
                for (url_raw, title_raw, visited_at, est_secs) in estimate_firefox_visit_durations(&rows, now_utc) {
                    ingest_row(
                        browser,
                        &url_raw,
                        &title_raw,
                        visited_at,
                        Some(est_secs),
                        &today_s,
                        &mut visits,
                        &mut duration_by_domain_today,
                        &mut visits_by_domain_today,
                        &mut latest_by_domain_today,
                    );
                }
            }
        }
    }

    visits.sort_by_key(|a| std::cmp::Reverse(a.visited_at));
    visits.dedup_by(|a, b| a.visited_at == b.visited_at && a.url == b.url);
    visits.truncate(80);

    let mut domains_today: Vec<WebDomainUsageDay> = visits_by_domain_today
        .into_iter()
        .map(|(domain, count)| {
            let active_secs = duration_by_domain_today.get(&domain).copied().unwrap_or(0);
            let (last_visited_at, last_url, last_title) = latest_by_domain_today
                .remove(&domain)
                .map_or((None, String::new(), String::new()), |(ts, u, t)| (Some(ts), u, t));
            WebDomainUsageDay {
                date: today_s.clone(),
                domain,
                visits: count,
                active_secs,
                last_url,
                last_title,
                last_visited_at,
            }
        })
        .collect();
    domains_today.sort_by(|a, b| {
        b.active_secs
            .cmp(&a.active_secs)
            .then_with(|| b.visits.cmp(&a.visits))
            .then_with(|| a.domain.cmp(&b.domain))
    });
    domains_today.truncate(50);

    ScannedWebHistory { domains_today, recent_visits: visits }
}

/// Estimates per-visit dwell time for Firefox-family browsers (whose `moz_historyvisits`
/// table omits visit duration) using chronological inter-visit intervals within the same
/// browsing session. Rapid redirects (`<= 2s`) count as 0s; gaps up to 15m accrue their
/// actual elapsed time; session breaks (`> 15m`) fall back to 30s; and an active trailing
/// visit accrues elapsed time up to 15m (monotonically preserved via `MAX` in SQLite).
fn estimate_firefox_visit_durations(
    rows: &[(String, String, DateTime<Utc>)],
    now_utc: DateTime<Utc>,
) -> Vec<(String, String, DateTime<Utc>, u64)> {
    let mut sorted = rows.to_vec();
    sorted.sort_by_key(|(_, _, dt)| *dt);
    let len = sorted.len();
    let mut out = Vec::with_capacity(len);
    for (i, (url, title, ts)) in sorted.iter().enumerate() {
        let est_secs = if let Some((_, _, next_ts)) = sorted.get(i + 1) {
            let gap = (*next_ts - *ts).num_seconds().max(0) as u64;
            if gap <= 2 {
                0
            } else if gap <= FIREFOX_SESSION_GAP_SECS {
                gap
            } else {
                FALLBACK_VISIT_SECS
            }
        } else {
            let since = (now_utc - *ts).num_seconds().max(0) as u64;
            if since <= FIREFOX_SESSION_GAP_SECS {
                since.clamp(FALLBACK_VISIT_SECS, FIREFOX_SESSION_GAP_SECS)
            } else {
                FALLBACK_VISIT_SECS
            }
        };
        out.push((url.clone(), title.clone(), *ts, est_secs));
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn ingest_row(
    browser: &str,
    url_raw: &str,
    title_raw: &str,
    visited_at: DateTime<Utc>,
    visit_secs: Option<u64>,
    today_s: &str,
    visits: &mut Vec<WebVisitRecord>,
    duration_by_domain_today: &mut HashMap<String, u64>,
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
        let est_secs = visit_secs
            .map(|s| s.min(MAX_SINGLE_VISIT_SECS))
            .unwrap_or(FALLBACK_VISIT_SECS);
        let entry = duration_by_domain_today.entry(domain.clone()).or_insert(0);
        *entry = entry.saturating_add(est_secs);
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

fn find_profile_files(root: &Path, filename: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return found;
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        let p = entry.path().join(filename);
        if p.is_file() {
            found.push(p);
        }
    }
    found.sort();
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

pub(crate) fn open_snapshot_connection(tmp: &Path) -> Result<Connection, rusqlite::Error> {
    let mut conn = Connection::open_with_flags(tmp, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .or_else(|_| Connection::open_with_flags(tmp, OpenFlags::SQLITE_OPEN_READ_ONLY))?;
    // The file is the child's, so its tables can be views that never finish.
    let deadline = Instant::now() + Duration::from_secs(1);
    conn.progress_handler(10_000, Some(move || Instant::now() > deadline))?;
    Ok(conn)
}

pub(crate) fn cleanup_snapshot(tmp: &Path) {
    let _ = fs::remove_file(tmp);
    for ext in ["-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{ext}", tmp.display()));
    }
}

type ChromiumVisitRow = (String, String, DateTime<Utc>, u64);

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

type HistoryCache = HashMap<PathBuf, (FileStamp, Vec<ChromiumVisitRow>)>;

fn history_cache() -> &'static Mutex<HistoryCache> {
    static CACHE: OnceLock<Mutex<HistoryCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn read_chromium_history(
    src: &Path,
    uid: u32,
    idx: usize,
    cutoff_utc: DateTime<Utc>,
    day_key: &str,
) -> Result<Vec<ChromiumVisitRow>, String> {
    let stamp = file_stamp(src, day_key);
    if let Some(ref st) = stamp
        && let Ok(cache) = history_cache().lock()
        && let Some((cached_stamp, rows)) = cache.get(src)
        && cached_stamp == st
    {
        return Ok(rows.clone());
    }
    let tmp = copy_sqlite_snapshot(src, uid, &format!("{uid}-{idx}"))?;
    let res = (|| -> Result<Vec<ChromiumVisitRow>, String> {
        let conn = open_snapshot_connection(&tmp)
            .map_err(|e| format!("open chromium db: {e}"))?;
        let cutoff_chrome_us = cutoff_utc.timestamp().saturating_add(CHROME_EPOCH_OFFSET_SECS).saturating_mul(1_000_000);
        let mut stmt = conn
            .prepare(
                "SELECT u.url, COALESCE(u.title, ''), v.visit_time, COALESCE(v.visit_duration, 0)
                 FROM visits v
                 JOIN urls u ON u.id = v.url
                 WHERE v.visit_time >= ?1
                 ORDER BY v.visit_time DESC
                 LIMIT 250",
            )
            .map_err(|e| format!("prepare chromium query: {e}"))?;
        let rows = stmt
            .query_map([cutoff_chrome_us], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .map_err(|e| format!("query chromium db: {e}"))?;
        let mut out = Vec::new();
        for row in rows.flatten() {
            let unix_secs = (row.2 / 1_000_000).saturating_sub(CHROME_EPOCH_OFFSET_SECS);
            if let Some(dt) = Utc.timestamp_opt(unix_secs, 0).single() {
                let dur_secs = (row.3.max(0) as u64) / 1_000_000;
                out.push((row.0, row.1, dt, dur_secs));
            }
        }
        Ok(out)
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
        Err(e) => debug!(path = %src.display(), error = %e, "skipped chromium history db"),
    }
    res
}

fn read_firefox_history(
    src: &Path,
    uid: u32,
    idx: usize,
    cutoff_utc: DateTime<Utc>,
    day_key: &str,
) -> Result<Vec<(String, String, DateTime<Utc>)>, String> {
    let stamp = file_stamp(src, day_key);
    if let Some(ref st) = stamp
        && let Ok(cache) = history_cache().lock()
        && let Some((cached_stamp, rows)) = cache.get(src)
        && cached_stamp == st
    {
        return Ok(rows.iter().map(|(u, t, dt, _)| (u.clone(), t.clone(), *dt)).collect());
    }
    let tmp = copy_sqlite_snapshot(src, uid, &format!("{uid}-{idx}"))?;
    let res = (|| -> Result<Vec<(String, String, DateTime<Utc>)>, String> {
        let conn = open_snapshot_connection(&tmp)
            .map_err(|e| format!("open firefox db: {e}"))?;
        let cutoff_us = cutoff_utc.timestamp().saturating_mul(1_000_000);
        let mut stmt = conn
            .prepare(
                "SELECT p.url, COALESCE(p.title, ''), h.visit_date
                 FROM moz_historyvisits h
                 JOIN moz_places p ON p.id = h.place_id
                 WHERE h.visit_date >= ?1
                 ORDER BY h.visit_date DESC
                 LIMIT 250",
            )
            .map_err(|e| format!("prepare firefox query: {e}"))?;
        let rows = stmt
            .query_map([cutoff_us], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
            })
            .map_err(|e| format!("query firefox db: {e}"))?;
        let mut out = Vec::new();
        for row in rows.flatten() {
            let unix_secs = row.2 / 1_000_000;
            if let Some(dt) = Utc.timestamp_opt(unix_secs, 0).single() {
                out.push((row.0, row.1, dt));
            }
        }
        Ok(out)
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
                let cached: Vec<ChromiumVisitRow> = rows.iter().map(|(u, t, dt)| (u.clone(), t.clone(), *dt, 0)).collect();
                cache.insert(src.to_path_buf(), (st, cached));
            }
        }
        Err(e) => debug!(path = %src.display(), error = %e, "skipped firefox history db"),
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

    #[test]
    fn an_endless_browser_database_does_not_stall_vesperd() {
        let dir = tempfile::tempdir().unwrap();
        let endless = "WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r)";
        let (chromium, firefox) = (dir.path().join("History"), dir.path().join("places.sqlite"));
        Connection::open(&chromium).unwrap().execute_batch(&format!(
            "CREATE TABLE urls (id, url, title); INSERT INTO urls VALUES (1, 'https://example.com', '');
             CREATE VIEW visits AS {endless} SELECT 1 AS url, n AS visit_time, 0 AS visit_duration FROM r;"
        )).unwrap();
        Connection::open(&firefox).unwrap().execute_batch(&format!(
            "CREATE TABLE moz_places (id, url, title); INSERT INTO moz_places VALUES (1, 'https://example.com', '');
             CREATE VIEW moz_historyvisits AS {endless} SELECT 1 AS place_id, n AS visit_date FROM r;"
        )).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(read_chromium_history(&chromium, me(), 0, Utc::now(), "day").map_or(0, |rows| rows.len()));
            let _ = tx.send(read_firefox_history(&firefox, me(), 1, Utc::now(), "day").map_or(0, |rows| rows.len()));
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
             CREATE TABLE visits (url, visit_time, visit_duration); INSERT INTO visits VALUES (1, {chrome_us}, 0);"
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
        assert!(scan_user_browser_history(home.path(), me() + 1, now).recent_visits.is_empty());
        assert_eq!(scan_user_browser_history(home.path(), me(), now).recent_visits.len(), 2);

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
             CREATE TABLE visits (id INTEGER PRIMARY KEY, url INTEGER, visit_time INTEGER, visit_duration INTEGER);",
        )
        .unwrap();
        let now_local = Local::now();
        let chrome_now_us = (now_local.to_utc().timestamp() + CHROME_EPOCH_OFFSET_SECS) * 1_000_000;
        conn.execute("INSERT INTO urls VALUES (1, 'https://www.youtube.com/watch?v=xyz', 'Cool Video')", []).unwrap();
        conn.execute("INSERT INTO visits VALUES (1, 1, ?1, ?2)", rusqlite::params![chrome_now_us, 120_000_000i64]).unwrap();

        let scanned = scan_user_browser_history(tmp_home.path(), me(), now_local);
        assert_eq!(scanned.domains_today.len(), 1);
        assert_eq!(scanned.domains_today[0].domain, "youtube.com");
        assert_eq!(scanned.domains_today[0].active_secs, 120);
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
                 CREATE TABLE visits (id INTEGER PRIMARY KEY, url INTEGER, visit_time INTEGER, visit_duration INTEGER);",
            )
            .unwrap();
            conn.execute("INSERT INTO urls VALUES (1, ?1, ?2)", rusqlite::params![url, title]).unwrap();
            conn.execute(
                "INSERT INTO visits VALUES (1, 1, ?1, ?2)",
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

        let scanned = scan_user_browser_history(tmp_home.path(), me(), now_local);
        let urls: Vec<&str> = scanned.recent_visits.iter().map(|v| v.url.as_str()).collect();
        assert_eq!(urls.len(), 3, "expected all 3 Brave Origin visits, got {urls:?}");
        assert!(urls.contains(&"https://www.khanacademy.org/math/algebra"));
        assert!(urls.contains(&"https://scratch.mit.edu/projects/123"));
        assert!(urls.contains(&"https://en.wikipedia.org/wiki/Linux"));
        assert!(scanned.recent_visits.iter().all(|v| v.browser == "Brave Origin"));
        assert_eq!(scanned.domains_today.len(), 3);
    }

    #[test]
    fn estimates_firefox_dwell_time_from_inter_visit_gaps() {
        let now = Utc::now();
        let rows = vec![
            // Rapid 1s redirect -> 0s
            ("https://youtu.be/abc".into(), "".into(), now - chrono::Duration::minutes(25)),
            // Watched video 1 for 8m before clicking video 2 -> 480s
            ("https://www.youtube.com/watch?v=1".into(), "Vid 1".into(), now - chrono::Duration::minutes(25) + chrono::Duration::seconds(1)),
            // Watched video 2 for 11m before clicking video 3 -> 660s
            ("https://www.youtube.com/watch?v=2".into(), "Vid 2".into(), now - chrono::Duration::minutes(17) + chrono::Duration::seconds(1)),
            // Active trailing visit started 6m ago -> 360s
            ("https://www.youtube.com/watch?v=3".into(), "Vid 3".into(), now - chrono::Duration::minutes(6) + chrono::Duration::seconds(1)),
        ];
        let est = estimate_firefox_visit_durations(&rows, now);
        assert_eq!(est.len(), 4);
        assert_eq!(est[0].3, 0);
        assert_eq!(est[1].3, 480);
        assert_eq!(est[2].3, 660);
        assert_eq!(est[3].3, 359);
    }
}
