#!/usr/bin/env node
// Zero-dependency headless Chromium UI smoke test for the Vesper Guardian Console PWA.
// Runs in CI (ubuntu-latest /usr/bin/google-chrome) and locally (Chromium / agent-browser Chrome).

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..');
const webDir = path.join(repoRoot, 'web');

function findChrome() {
  const candidates = [
    process.env.CHROME_BIN,
    '/usr/bin/google-chrome',
    '/usr/bin/google-chrome-stable',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
  ].filter(Boolean);
  for (const p of candidates) {
    if (fs.existsSync(p)) return p;
  }
  const abDir = path.join(os.homedir(), '.agent-browser', 'browsers');
  if (fs.existsSync(abDir)) {
    const dirs = fs.readdirSync(abDir).filter((d) => d.startsWith('chrome-')).sort();
    const last = dirs.at(-1);
    if (last) {
      const bin = path.join(abDir, last, 'chrome');
      if (fs.existsSync(bin)) return bin;
    }
  }
  throw new Error('No Chrome/Chromium binary found (set CHROME_BIN to override)');
}

function buildFixture() {
  const now = new Date();
  const iso = (minsAgo = 0) => new Date(now.getTime() - minsAgo * 60000).toISOString();
  const isoAhead = (minsAhead = 0) => new Date(now.getTime() + minsAhead * 60000).toISOString();
  const dayStr = (daysAgo) => {
    const d = new Date(now.getTime() - daysAgo * 86400000);
    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
  };

  const DARK_THEME = {
    name: 'miasma', mode: 'dark',
    bg: '#1c1b19', panel: '#22211e', panel2: '#2a2824', surface: '#23221f',
    fg: '#d7c483', mute: '#a79b78', dim: '#78715a',
    o1: '#c9a554', o2: '#78824b', o3: '#5f875f', on_accent: '#1a1a16',
    ok: '#5f875f', warn: '#d7af5f', danger: '#b36d43', plan: '#8a7dff',
  };
  const LIGHT_THEME = {
    name: 'rose-pine-dawn', mode: 'light',
    bg: '#faf4ed', panel: '#fffaf3', panel2: '#f2e9e1', surface: '#fffaf3',
    fg: '#575279', mute: '#797593', dim: '#6e6a86',
    o1: '#d7827e', o2: '#ea9d34', o3: '#b4637a', on_accent: '#1f1d2e',
    ok: '#286983', warn: '#b87414', danger: '#b4637a', plan: '#907aa9',
  };

  const bedtimes = (weekdayMins, weekendMins) => [
    { day_mask: 0b0011111, daily_limit_mins: weekdayMins, allowed_windows: [{ start: '07:00:00', end: '20:30:00' }] },
    { day_mask: 0b1100000, daily_limit_mins: weekendMins, allowed_windows: [{ start: '07:30:00', end: '21:30:00' }] },
  ];
  // Fields a child does not set get these defaults.
  const child = (number, username, { request_eligibility, app_usage_today = [], ...status }, { web_policy, ...rules }) => ({
    status: {
      child: { uid: 1000000 + number, username, display_name: username[0].toUpperCase() + username.slice(1), enabled: true },
      online: true, session_locked: false, idle: false, active_device_name: `${username}-laptop`,
      time_bank_mins: 0, holiday_today: false, remote_enabled: true, focus_mode: { active: false }, access: null, fun_time: { weekday_mins: 60, weekend_mins: 120 },
      ...(request_eligibility && { request_eligibility }), app_usage_today,
      ...status,
    },
    schedules: [], focus_windows: [], app_rules: [],
    web_policy: { enabled: true, dns_server: null, block_doh_dot: true, apply_browser_policies: false, force_safe_search: true, disable_incognito: true, disable_devtools: false, blocked_domains: [], allowed_domains: [], ...web_policy },
    web_rules: [],
    ...rules,
  });

  const overview = {
    actor: 'jordan@example.com',
    auth_mode: 'tailscale',
    version: '0.11.1',
    theme: DARK_THEME,
    setup: {
      owner: { username: 'jordan', display_name: 'Jordan', tailscale_login: 'jordan@example.com' },
      pin_configured: true,
      child_count: 5,
      tailscale: { installed: true, running: true, serve_active: true, serve_port: 8443, serve_url: 'https://hub.family.ts.net:8443', dns_name: 'hub.family.ts.net' },
      web_access: { local_port: 8480, local_url: 'http://127.0.0.1:8480', lan_enabled: true, lan_urls: ['http://192.168.1.40:8480'] },
      candidate_accounts: [],
      co_guardians: ['sam@example.com'],
      reward_presets: [{ label: 'Chores', minutes: 30 }, { label: 'Reading', minutes: 30 }],
      pam: { installed: true, target_file: '/etc/pam.d/system-auth' },
    },
    sync: {
      role: 'hub', device_id: 'hub-desktop', device_name: 'Living Room Hub',
      redirect_hub_url: null,
      devices: [
        { device_id: 'alex-laptop', device_name: 'alex-laptop', platform: 'linux', version: '0.11.1', online: true, gliff_ready: true, ssh_host: 'alex-laptop.family.ts.net', active_users: ['alex'], local_users: [{ username: 'alex', display_name: 'Alex' }, { username: 'maya', display_name: 'Maya' }, { username: 'robin', display_name: 'Robin' }], own_key: true, unconfirmed_children: ['maya'] },
        { device_id: 'maya-desktop', device_name: 'maya-desktop', platform: 'linux', version: '0.11.0', online: true, gliff_ready: true, ssh_host: 'maya-desktop.family.ts.net', active_users: ['maya'], local_users: [{ username: 'maya', display_name: 'Maya' }], own_key: true, refused_at: iso(2), refused_reason: 'another computer at 192.168.1.44 (accounts: maya) also syncs as this one, and rule changes no longer reach it. On that computer, unpair it from the Hub, restart it, and pair it again with a code.' },
        { device_id: 'leo-tablet', device_name: 'leo-tablet', role: 'spoke', platform: 'android', version: '0.11.1', last_seen: iso(3), online: true, gliff_ready: false, active_users: ['leo'], local_users: [{ username: 'leo', display_name: 'Leo' }] },
      ],
      unclaimed: [],
    },
    guardian_tokens: [
      { id: 'gtok-1', label: 'Living Room Workstation', created_by: 'jordan', created_at: iso(180), last_used_at: iso(5) },
    ],
    maint: {
      devices: [
        { device_id: 'hub-server', device_name: 'hub-server', platform: 'linux', is_local: true, online: true, distro: 'nixos', is_omarchy: false, pkg_manager: 'nixos', has_flatpak: false, pending_system_updates: 0, pending_flatpak_updates: 0, reboot_required: false },
        { device_id: 'alex-laptop', device_name: 'alex-laptop', tray_version: '0.10.9', platform: 'linux', is_local: false, online: false, distro: 'omarchy', is_omarchy: true, pkg_manager: 'pacman', has_flatpak: true, pending_system_updates: 0, pending_flatpak_updates: 0, reboot_required: false },
        { device_id: 'maya-desktop', device_name: 'maya-desktop', tray_version: '0.10.9', platform: 'linux', is_local: false, online: true, distro: 'omarchy', is_omarchy: true, pkg_manager: 'pacman', has_flatpak: false, pending_system_updates: 0, pending_flatpak_updates: 0, reboot_required: false },
        { device_id: 'leo-tablet', device_name: 'leo-tablet', platform: 'android', is_local: false, online: true, distro: 'android', is_omarchy: false, pkg_manager: 'apk', has_flatpak: false, pending_system_updates: 0, pending_flatpak_updates: 0, reboot_required: false },
      ],
      jobs: [],
      release: { current_version: '0.11.1', latest_version: '0.11.0', // An older release check than the Hub itself.
        update_available: false, source: 'pkg.deusvult.dev', auto_update: { enabled: true, only_when_idle: true, include_spokes: true } },
    },
    remote: {
      gliff_server_installed: true, sshd_active: true, sshd_config_installed: true, tailscale_host: 'hub.family.ts.net',
      keys: [{ id: 'k1', label: 'Jordan', public_key: `ssh-ed25519 ${'A'.repeat(68)}`, created_at: iso(500) }],
      children: [
        { username: 'alex', display_name: 'Alex', enabled: true, active_session: null, computers: [
          { device_name: 'alex-laptop', host: 'alex-laptop.family.ts.net', online: true, in_use: true, problem: null },
          { device_name: 'den-desktop', host: '192.168.1.60', online: false, in_use: false, problem: null }] },
        { username: 'maya', display_name: 'Maya', enabled: true, active_session: null, computers: [
          { device_name: 'maya-desktop', host: 'maya-desktop.family.ts.net', online: true, in_use: true, problem: "maya-desktop can't share its screen yet: SSH is off." }] },
        { username: 'leo', display_name: 'Leo', enabled: false, active_session: null, computers: [] },
      ],
    },
    local_ai: {
      omarchy_local_ai_installed: true,
      tailscale_running: true,
      tailscale_dns: 'hub.family.ts.net',
      host: {
        host: 'dad-spark',
        dns: 'dad-spark.family.ts.net',
        revision: 3,
        updated_at: iso(15),
        models: [
          { recipe: 'qwen3.8-27b-gufo', name: 'Qwen3.8 27B', vendor: 'qwen', unit: 'active', ctx: 131072, max_tokens: 16384, input: ['text'] },
          { recipe: 'inkling-2-mini', name: 'Inkling 2 Mini', vendor: 'thinking-machines', unit: 'inactive', ctx: 262144, max_tokens: 16384, input: ['text'] },
        ],
      },
      host_report: { host: 'dad-spark', tailscale_ip: '100.64.0.7', problem: null },
      children: [
        { username: 'alex', display_name: 'Alex', policy: { enabled: true, allowed_recipes: ['qwen3.8-27b-gufo'], preferred_harness: 'auto', omp_auto_approve: false }, laptops: [{ device_name: 'alex-laptop', online: true, check: { result: 'ok', tailscale_ip: '100.64.0.9', checked_at: iso(1) } }] },
        { username: 'maya', display_name: 'Maya', laptops: [{ device_name: 'maya-desktop', online: true, check: { result: 'unreachable', tailscale_ip: '100.64.0.8', checked_at: iso(1) } }], policy: { enabled: false, allowed_recipes: [], preferred_harness: 'auto', omp_auto_approve: false } },
      ],
    },
    notifications: { webhook_url: 'https://ntfy.family.ts.net/vesper', pwa_url: 'https://hub.family.ts.net:8443', on_requests: true, on_security_alerts: true, weekly_digest: true, quiet_start: '21:30', quiet_end: '07:00', min_request_interval_mins: 5 },
    pending_requests: [
      { id: 'req-1', username: 'maya', kind: 'more_time', requested_mins: 20, note: 'Finishing art project', status: 'pending', created_at: iso(4) },
      { id: 'req-2', username: 'sam', kind: 'unlock_app', target: 'steam:413150', requested_mins: 30, note: 'Finished math homework — can I play Stardew?', status: 'pending', created_at: iso(2) },
    ],
    children: [
      child(1, 'alex', {
        time_bank_mins: 45,
        focus_mode: { active: true, reason: 'Homework', pause_budget: true, scheduled: false },
        access: { allowed: true, active_secs_today: 4320, daily_limit_secs: 7200, bonus_secs_today: 0, remaining_secs: 2880, warning_level: 'none', limited_by_window: false },
        request_eligibility: {
          allowed: false,
          reason: 'approved_cooldown',
          wait_secs: 1200,
          retry_at: isoAhead(20),
          grant_expires_at: isoAhead(30),
          active_kind: 'unlock_app',
          active_target: 'steam:413150',
          message: 'Approved app unlock active; can request again 10m before expiry',
        },
        app_usage_today: [{ app_key: 'steam:413150', app_label: 'Stardew Valley', active_secs: 2520, blocked_attempts: 0 }],
      }, {
        schedules: bedtimes(120, 180),
        focus_windows: [{ id: 'fw1', label: 'Homework', day_mask: 0b0011111, window: { start: '15:30:00', end: '17:00:00' }, pause_budget: true }],
        app_rules: [
          { id: 'ar1', label: 'All Games', match_type: 'category', match_value: 'games', action: 'limit', daily_limit_mins: 60 },
          { id: 'ar2', label: 'Discord', match_type: 'flatpak', match_value: 'com.discordapp.Discord', action: 'block' },
        ],
        web_rules: [{ id: 'wr1', domain: 'youtube.com', action: 'limit', daily_limit_mins: 30 }],
      }),
      child(2, 'maya', {
        active_device_name: 'maya-desktop',
        time_bank_mins: 30,
        access: { allowed: true, active_secs_today: 3180, daily_limit_secs: 10800, bonus_secs_today: 0, remaining_secs: 4200, warning_level: 'none', limited_by_window: true, window_ends_at: '21:30' },
        request_eligibility: {
          allowed: false,
          reason: 'pending_request',
          wait_secs: 0,
          active_kind: 'more_time',
          message: 'A request is already pending for Maya',
        },
      }, { schedules: bedtimes(120, 180), web_policy: { dns_server: '1.1.1.3' } }),
      child(3, 'leo', {
        access: { allowed: false, lock_reason: 'daily_limit_reached', active_secs_today: 3600, daily_limit_secs: 3600, bonus_secs_today: 0, remaining_secs: 0, warning_level: 'none', limited_by_window: false },
      }, { schedules: [{ day_mask: 0b0011111, daily_limit_mins: 60, allowed_windows: [] }], web_policy: { enabled: false } }),
      child(4, 'sam', {
        time_bank_mins: 15,
        access: { allowed: true, active_secs_today: 5400, daily_limit_secs: null, bonus_secs_today: 0, remaining_secs: 18000, warning_level: 'none', limited_by_window: true, window_ends_at: '20:30' },
        active_app_limits: [
          { label: 'All Games', match_type: 'category', match_value: 'games', action: 'block', used_secs_today: 0, daily_limit_secs: null, remaining_secs: 0, allowed_now: false },
          { label: 'Chat & Social Apps', match_type: 'category', match_value: 'chat', action: 'block', used_secs_today: 0, daily_limit_secs: null, remaining_secs: 0, allowed_now: false },
        ],
        active_web_rules_count: 4,
        requestable_games: [
          { app_key: 'steam:413150', label: 'Stardew Valley', source: 'steam', allowed_now: false, remaining_secs: 0 },
          { app_key: 'flatpak:org.vinegarhq.Sober', label: 'Sober', source: 'flatpak', allowed_now: false, remaining_secs: 0 },
        ],
      }, {
        schedules: bedtimes(null, null),
        app_rules: [
          { id: 'ar-sam-1', label: 'All Games', match_type: 'category', match_value: 'games', action: 'block' },
          { id: 'ar-sam-2', label: 'Chat & Social Apps', match_type: 'category', match_value: 'chat', action: 'block' },
        ],
        web_rules: ['instagram.com', 'tiktok.com', 'snapchat.com', 'reddit.com'].map((domain, i) => ({ id: `wr-sam-${i + 1}`, domain, action: 'block' })),
      }),
      child(5, 'zoe', {
        online: false,
        active_device_name: 'sam-laptop',
        remote_enabled: false,
        access: { allowed: true, active_secs_today: 900, daily_limit_secs: 3600, bonus_secs_today: 0, remaining_secs: 2700, warning_level: 'none', limited_by_window: false },
        request_eligibility: {
          allowed: false,
          reason: 'approved_cooldown',
          wait_secs: 900,
          active_kind: 'more_time',
          message: 'Approved extra time active; can request again 10m before expiry',
        },
      }, { schedules: [{ day_mask: 0b0011111, daily_limit_mins: 60, allowed_windows: [] }], web_policy: { enabled: false } }),
    ],
    audit: [
      { timestamp: iso(4), severity: 'info', actor: 'maya', action: 'request_created', details: 'maya requested +20m' },
      { timestamp: iso(8), severity: 'info', actor: 'alex', action: 'request_rate_limited', details: 'rate-limited alex request during cooldown' },
      { timestamp: iso(12), severity: 'warn', actor: 'alex', action: 'app_blocked', details: 'blocked Discord for alex' },
      { timestamp: iso(25), severity: 'warn', actor: 'sam', action: 'pin_unlock_failed', details: 'failed parent PIN attempt on sam-laptop' },
      { timestamp: iso(40), severity: 'info', actor: 'jordan', action: 'family_resumed', details: 'resumed household devices' },
    ],
  };

  const makeDays = (secsArr) => [6, 5, 4, 3, 2, 1, 0].map((d, i) => ({
    date: dayStr(d),
    active_secs: secsArr[i],
    idle_secs: 0,
    bonus_mins: 0,
  }));
  const sumSecs = (arr) => arr.reduce((a, b) => a + b, 0);

  const alexDays = [4200, 5100, 3600, 8100, 5400, 9780, 4320];
  const mayaDays = [3000, 3600, 2700, 4200, 4800, 6000, 3180];
  const leoDays = [1800, 2400, 3600, 3000, 2100, 3600, 3600];
  const samDays = [5400, 4800, 6300, 5100, 6600, 7200, 5400];
  const zoeDays = [900, 1200, 600, 1500, 900, 1800, 900];

  const reportsByKid = {
    alex: {
      report: { total_active_secs: sumSecs(alexDays), days: makeDays(alexDays) },
      app_usage: [
        { date: dayStr(0), app_key: 'steam:413150', app_label: 'Stardew Valley', category: 'games', active_secs: 2520, blocked_attempts: 0 },
        { date: dayStr(0), app_key: 'flatpak:com.discordapp.Discord', app_label: 'Discord', category: 'chat', active_secs: 0, blocked_attempts: 2 },
      ],
      web_domains: [
        { date: dayStr(0), domain: 'youtube.com', visits: 10, active_secs: 1440, last_url: 'https://www.youtube.com/watch?v=test', last_title: 'Redstone Guide', last_visited_at: iso(10) },
      ],
      web_visits: [
        { date: dayStr(0), domain: 'youtube.com', url: 'https://www.youtube.com/watch?v=test', title: 'Redstone Guide', browser: 'Firefox', visited_at: iso(10) },
      ],
    },
    maya: {
      report: { total_active_secs: sumSecs(mayaDays), days: makeDays(mayaDays) },
      app_usage: [
        { date: dayStr(0), app_key: 'flatpak:org.kde.krita', app_label: 'Krita', category: 'creative', active_secs: 2400, blocked_attempts: 0 },
      ],
      web_domains: [
        { date: dayStr(0), domain: 'youtube.com', visits: 6, active_secs: 960, last_url: 'https://www.youtube.com/watch?v=art101', last_title: 'Digital Painting Tips', last_visited_at: iso(6) },
        { date: dayStr(0), domain: 'khanacademy.org', visits: 8, active_secs: 1800, last_url: 'https://www.khanacademy.org/math/geometry', last_title: 'Geometry Practice', last_visited_at: iso(18) },
      ],
      web_visits: [
        { date: dayStr(0), domain: 'youtube.com', url: 'https://www.youtube.com/watch?v=art101', title: 'Digital Painting Tips', browser: 'Brave', visited_at: iso(6) },
        { date: dayStr(0), domain: 'khanacademy.org', url: 'https://www.khanacademy.org/math/geometry', title: 'Geometry Practice', browser: 'Brave', visited_at: iso(18) },
      ],
    },
    leo: {
      report: { total_active_secs: sumSecs(leoDays), days: makeDays(leoDays) },
      app_usage: [
        { date: dayStr(0), app_key: 'flatpak:org.prismlauncher.PrismLauncher', app_label: 'Prism Launcher', category: 'games', active_secs: 1800, blocked_attempts: 0 },
      ],
      web_domains: [
        { date: dayStr(0), domain: 'scratch.mit.edu', visits: 5, active_secs: 1200, last_url: 'https://scratch.mit.edu/projects/12345', last_title: 'Space Maze Project', last_visited_at: iso(22) },
      ],
      web_visits: [
        { date: dayStr(0), domain: 'scratch.mit.edu', url: 'https://scratch.mit.edu/projects/12345', title: 'Space Maze Project', browser: 'Chromium', visited_at: iso(22) },
      ],
    },
    sam: {
      report: { total_active_secs: sumSecs(samDays), days: makeDays(samDays) },
      app_usage: [
        { date: dayStr(0), app_key: 'desktop:code.desktop', app_label: 'VS Code', category: 'dev', active_secs: 3600, blocked_attempts: 0 },
        { date: dayStr(0), app_key: 'steam:413150', app_label: 'Stardew Valley', category: 'games', active_secs: 0, blocked_attempts: 1 },
      ],
      web_domains: [
        { date: dayStr(0), domain: 'youtube.com', visits: 4, active_secs: 720, last_url: 'https://www.youtube.com/watch?v=rust01', last_title: 'Rust Async Explained', last_visited_at: iso(14) },
        { date: dayStr(0), domain: 'wikipedia.org', visits: 9, active_secs: 1500, last_url: 'https://en.wikipedia.org/wiki/Solar_System', last_title: 'Solar System', last_visited_at: iso(30) },
      ],
      web_visits: [
        { date: dayStr(0), domain: 'youtube.com', url: 'https://www.youtube.com/watch?v=rust01', title: 'Rust Async Explained', browser: 'Firefox', visited_at: iso(14) },
        { date: dayStr(0), domain: 'wikipedia.org', url: 'https://en.wikipedia.org/wiki/Solar_System', title: 'Solar System', browser: 'Firefox', visited_at: iso(30) },
      ],
    },
    zoe: {
      report: { total_active_secs: sumSecs(zoeDays), days: makeDays(zoeDays) },
      app_usage: [],
      web_domains: [
        { date: dayStr(0), domain: 'pbskids.org', visits: 4, active_secs: 600, last_url: 'https://pbskids.org/games', last_title: 'PBS Kids Games', last_visited_at: iso(45) },
      ],
      web_visits: [
        { date: dayStr(0), domain: 'pbskids.org', url: 'https://pbskids.org/games', title: 'PBS Kids Games', browser: 'Chromium', visited_at: iso(45) },
      ],
    },
  };

  return { DARK_THEME, LIGHT_THEME, overview, reportsByKid };
}

async function startMockServer() {
  const { DARK_THEME, LIGHT_THEME, overview, reportsByKid } = buildFixture();
  let activeTheme = DARK_THEME;
  let nextId = 50;
  const recordedGrants = [];
  const recordedMaintJobs = [];
  const sent = []; // Every write the console makes: ['PUT /api/...', body].
  const live = { streams: new Set(), status: 200, overviewReads: 0, signedOut: false };
  const mime = { '.html': 'text/html; charset=utf-8', '.css': 'text/css; charset=utf-8', '.js': 'application/javascript; charset=utf-8', '.svg': 'image/svg+xml', '.webmanifest': 'application/manifest+json' };

  const readBody = (req) => new Promise((resolve) => {
    let s = '';
    req.on('data', (c) => { s += c; });
    req.on('end', () => { try { resolve(s ? JSON.parse(s) : {}); } catch { resolve({}); } });
  });

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1');
    if (url.pathname === '/mock/theme') {
      const mode = url.searchParams.get('mode');
      activeTheme = mode ? (mode === 'light' ? LIGHT_THEME : DARK_THEME) : await readBody(req);
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    if (url.pathname.startsWith('/api/auth/')) {
      live.signedOut = url.pathname === '/api/auth/logout';
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    if (live.signedOut && url.pathname.startsWith('/api/')) {
      res.writeHead(401, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ error: 'Sign in required', auth_required: true }));
      return;
    }
    if (url.pathname === '/api/overview') {
      live.overviewReads += 1;
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ...overview, theme: activeTheme }));
      return;
    }
    if (req.method === 'POST' && url.pathname.endsWith('/local-ai')) {
      const u = url.pathname.split('/')[3];
      const body = await readBody(req);
      const entry = overview.local_ai.children.find((c) => c.username === u);
      if (entry) {
        entry.policy = {
          enabled: Boolean(body.enabled),
          allowed_recipes: Array.isArray(body.allowed_recipes) ? body.allowed_recipes : [],
          preferred_harness: body.preferred_harness || 'auto',
          omp_auto_approve: Boolean(body.omp_auto_approve),
        };
      }
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    if (req.method === 'POST' && url.pathname === '/api/local-ai/clear') {
      overview.local_ai.host = null;
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    if (url.pathname === '/api/activity/report') {
      const children = {};
      for (const kid of overview.children) {
        const u = kid.status.child.username;
        const base = reportsByKid[u] || reportsByKid.alex;
        children[u] = { ...base, web_rules: kid.web_rules };
      }
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ days: 7, children }));
      return;
    }
    if (url.pathname.includes('/report')) {
      const u = url.pathname.split('/')[3];
      const kid = overview.children.find((k) => k.status.child.username === u) || overview.children[0];
      const base = reportsByKid[kid.status.child.username] || reportsByKid.alex;
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ...base, web_rules: kid.web_rules }));
      return;
    }
    if (url.pathname === '/api/apps/installed') {
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ apps: [
        { label: 'Stardew Valley', match_type: 'steam_app_id', match_value: '413150', source: 'steam', category: 'games', device_name: 'alex-laptop' },
        { label: 'Krita', match_type: 'flatpak', match_value: 'org.kde.krita', source: 'flatpak', category: null, device_name: 'maya-desktop' },
        { label: 'Netflix', match_type: 'desktop_id', match_value: 'Netflix', source: 'webapp', category: null, device_name: 'alex-laptop' },
      ] }));
      return;
    }
    if (url.pathname === '/api/events') {
      res.writeHead(live.status, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache' });
      if (live.status !== 200) { live.status = 200; res.end(); return; }
      res.write('retry: 100\n\n');
      live.streams.add(res);
      res.on('close', () => live.streams.delete(res));
      return;
    }
    if (req.method === 'POST' || req.method === 'PUT' || req.method === 'DELETE') {
      const body = await readBody(req);
      sent.push([`${req.method} ${url.pathname}`, body]);
      const segs = url.pathname.split('/').filter(Boolean);
      if (url.pathname === '/api/hub/erase') {
        res.writeHead(409, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ error: "Nothing was erased, because this computer's Tailscale address is still open: run: sudo tailscale serve --https=8443 off." }));
        return;
      }
      if (segs[0] === 'api' && segs[1] === 'kids' && segs[3] === 'schedule' && req.method === 'PUT') {
        const kid = overview.children.find((k) => k.status.child.username === segs[2]);
        if (kid && Array.isArray(body.schedules)) kid.schedules = body.schedules;
      } else if (segs[0] === 'api' && segs[1] === 'kids' && segs[3] === 'bedtime-logout' && req.method === 'PUT') {
        overview.children.find((k) => k.status.child.username === segs[2]).status.bedtime_logout = body.enabled;
      } else if (segs[0] === 'api' && segs[1] === 'kids' && segs[3] === 'bedtime-no-login' && req.method === 'PUT') {
        overview.children.find((k) => k.status.child.username === segs[2]).status.bedtime_no_login = body.enabled;
      } else if (segs[0] === 'api' && segs[1] === 'kids' && segs[3] === 'fun-time' && req.method === 'PUT') {
        overview.children.find((k) => k.status.child.username === segs[2]).status.fun_time = body;
      } else if (segs[0] === 'api' && segs[1] === 'kids' && segs[3] === 'apps' && req.method === 'POST') {
        const kid = overview.children.find((k) => k.status.child.username === segs[2]);
        if (kid) {
          kid.app_rules.push({
            id: `ar${++nextId}`,
            label: body.label,
            match_type: body.match_type,
            match_value: body.match_value,
            action: body.action,
            daily_limit_mins: body.daily_limit_mins ?? null,
            allowed_day_mask: body.allowed_day_mask ?? null,
            allowed_window: body.allowed_window ?? null,
          });
        }
      } else if (segs[0] === 'api' && segs[1] === 'apps' && segs[2] && req.method === 'DELETE') {
        for (const kid of overview.children) {
          kid.app_rules = kid.app_rules.filter((r) => r.id !== segs[2]);
        }
      } else if (segs[0] === 'api' && segs[1] === 'maint' && segs[2] === 'jobs' && req.method === 'POST') {
        recordedMaintJobs.push(segs[4] ? segs.slice(3) : body);
      } else if (segs[0] === 'api' && segs[1] === 'kids' && segs[3] === 'grant' && req.method === 'POST') {
        recordedGrants.push({ username: segs[2], ...body });
      } else if (segs[0] === 'api' && segs[1] === 'kids' && segs[3] === 'web-rules' && req.method === 'POST') {
        const kid = overview.children.find((k) => k.status.child.username === segs[2]);
        if (kid) {
          kid.web_rules = kid.web_rules.filter((r) => r.domain !== body.domain);
          kid.web_rules.push({ id: `wr${++nextId}`, domain: body.domain, action: body.action, daily_limit_mins: body.daily_limit_mins || null });
        }
      } else if (segs[0] === 'api' && segs[1] === 'web-rules' && segs[2] && req.method === 'DELETE') {
        for (const kid of overview.children) {
          kid.web_rules = kid.web_rules.filter((r) => r.id !== segs[2]);
        }
      } else if (segs[0] === 'api' && segs[1] === 'settings' && segs[2] === 'notifications' && req.method === 'PUT') {
        overview.notifications = { ...overview.notifications, ...body };
      } else if (segs[0] === 'api' && segs[1] === 'tokens' && req.method === 'POST') {
        const rec = { id: `gtok-${++nextId}`, label: body.label || 'Parent Desktop', created_by: 'jordan', created_at: new Date().toISOString(), last_used_at: null };
        overview.guardian_tokens.push(rec);
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ ok: true, data: { payload: { token: `vsp_mock_guardian_token_${nextId}`, record: rec } } }));
        return;
      } else if (segs[0] === 'api' && segs[1] === 'tokens' && segs[2] && req.method === 'DELETE') {
        overview.guardian_tokens = overview.guardian_tokens.filter((t) => t.id !== segs[2]);
      } else if (segs[0] === 'api' && segs[1] === 'sync' && segs[2] === 'pairing' && req.method === 'POST') {
        res.end(JSON.stringify({ ok: true, data: { payload: { hub_url: 'https://hub.family.ts.net:8443', lan_hub_url: 'http://192.168.1.10:8480', sync_token: `vsk_mock_setup_key_${++nextId}` } } }));
        return;
      } else if (segs[0] === 'api' && segs[1] === 'sync' && segs[2] === 'redirect' && req.method === 'POST') {
        overview.sync.redirect_hub_url = body.new_hub_url || null;
      }
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ok: true, data: { payload: {} } }));
      return;
    }
    const fp = path.join(webDir, url.pathname === '/' ? 'index.html' : url.pathname);
    if (fs.existsSync(fp) && fs.statSync(fp).isFile()) {
      res.writeHead(200, { 'Content-Type': mime[path.extname(fp)] || 'application/octet-stream' });
      fs.createReadStream(fp).pipe(res);
      return;
    }
    res.writeHead(404);
    res.end('not found');
  });

  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return { server, port: server.address().port, recordedGrants, recordedMaintJobs, overview, reportsByKid, live, sent };
}

class CdpClient {
  constructor(ws) {
    this.ws = ws;
    this.id = 0;
    this.pending = new Map();
    this.errors = [];
    this.links = [];
    ws.addEventListener('message', (ev) => {
      const msg = JSON.parse(String(ev.data));
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.error.message));
        else resolve(msg.result);
      } else if (msg.method === 'Runtime.exceptionThrown') {
        this.errors.push(msg.params?.exceptionDetails?.text || 'Uncaught exception');
      } else if (msg.method === 'Log.entryAdded' && msg.params?.entry?.level === 'error') {
        this.errors.push(msg.params.entry.text);
      } else if (msg.method === 'Page.frameRequestedNavigation') {
        this.links.push(msg.params.url);
      }
    });
  }
  send(method, params = {}) {
    const id = ++this.id;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async eval(expression) {
    const res = await this.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (res.exceptionDetails) {
      throw new Error(`Eval error: ${res.exceptionDetails.exception?.description || res.exceptionDetails.text}`);
    }
    return res.result?.value;
  }
  async waitFor(fnExpr, timeoutMs = 8000) {
    const start = Date.now();
    while (Date.now() - start < timeoutMs) {
      // A page with a request open is about to be drawn again.
      if (await this.eval(`!window.openRequests && Boolean((${fnExpr})())`)) return;
      await new Promise((r) => setTimeout(r, 60));
    }
    throw new Error(`Timed out waiting for: ${fnExpr}`);
  }
  async setViewport(width, height) {
    await this.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile: width < 600 });
    await this.eval('new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))');
  }
}

async function launchChrome(chromeBin) {
  const userDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'vesper-ui-smoke-'));
  const proc = spawn(chromeBin, [
    '--headless=new', '--no-sandbox', '--disable-gpu', '--disable-dev-shm-usage',
    '--disable-features=BackForwardCache', '--remote-debugging-port=0', `--user-data-dir=${userDataDir}`, 'about:blank',
  ], { stdio: ['ignore', 'pipe', 'pipe'] });

  const wsUrl = await new Promise((resolve, reject) => {
    let stderr = '';
    const timer = setTimeout(() => reject(new Error(`Chrome startup timeout: ${stderr}`)), 15000);
    proc.stderr.on('data', (chunk) => {
      stderr += chunk.toString();
      const m = stderr.match(/DevTools listening on (ws:\/\/[^\s]+)/);
      if (m) { clearTimeout(timer); resolve(m[1]); }
    });
    proc.on('exit', (code) => { clearTimeout(timer); reject(new Error(`Chrome exited (${code}): ${stderr}`)); });
  });

  const baseHttp = wsUrl.replace(/^ws:\/\//, 'http://').split('/devtools/')[0];
  const targets = await (await fetch(`${baseHttp}/json/list`)).json();
  const pageTarget = targets.find((t) => t.type === 'page') || targets[0];
  const ws = new WebSocket(pageTarget.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve, { once: true });
    ws.addEventListener('error', reject, { once: true });
  });
  const cdp = new CdpClient(ws);
  await cdp.send('Page.enable');
  await cdp.send('Runtime.enable');
  await cdp.send('Log.enable');

  return {
    cdp,
    cleanup: () => {
      try { ws.close(); } catch {}
      try { proc.kill('SIGKILL'); } catch {}
      try { fs.rmSync(userDataDir, { recursive: true, force: true }); } catch {}
    },
  };
}

/** In the page: every visible text whose contrast with what is behind it is below 3 to 1. Of a gradient, behind the text or in it, the worst color counts. Disabled controls are left out. */
function faintTexts() {
  const color = (c) => { const v = c.match(/[\d.]+/g).map(Number); return [...v.slice(0, 3).map((x) => (c.startsWith('color(') ? x * 255 : x)), v[3] ?? 1]; };
  const over = (a, b) => [0, 1, 2].map((i) => a[i] * a[3] + b[i] * (1 - a[3]));
  const luminance = (c) => c.reduce((sum, v, i) => sum + [0.2126, 0.7152, 0.0722][i] * (v <= 10.02 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4), 0);
  const faint = new Set();
  const texts = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while (texts.nextNode()) {
    const text = texts.currentNode.data.trim(), el = texts.currentNode.parentElement;
    if (!/[A-Za-z0-9]/.test(text) || el.closest(':disabled, script, style, option') || !el.getClientRects().length || !el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    let opacity = 1, inks = [], behind = [[255, 255, 255]];
    const styles = [];
    for (let e = el; e; e = e.parentElement) styles.unshift(getComputedStyle(e));
    for (const s of styles) {
      const fill = color(s.backgroundColor);
      behind = behind.map((b) => over(fill, b));
      const stops = s.backgroundImage.includes('gradient') ? s.backgroundImage.match(/(rgba?|color)\([^()]*\)/g).map(color) : [];
      inks = s.backgroundClip === 'text' ? stops : [color(s.color)];
      if (stops.length && s.backgroundClip !== 'text') behind = stops.flatMap((stop) => behind.map((b) => over(stop, b)));
      opacity *= Number(s.opacity);
    }
    const contrast = Math.min(...inks.flatMap(([r, g, b, alpha]) => behind.map((back) => {
      const [low, high] = [luminance(over([r, g, b, alpha * opacity], back)), luminance(back)].sort((x, y) => x - y);
      return (high + 0.05) / (low + 0.05);
    })));
    if (contrast < 3) faint.add(`"${text.slice(0, 40)}" has a contrast of ${contrast.toFixed(1)}`);
  }
  return [...faint];
}

/** With VESPER_THEMES, only measures the page in the themes that tests/themes/run.sh prepared. */
async function checkThemes(cdp, baseUrl, dir) {
  const faint = [];
  for (const theme of JSON.parse(fs.readFileSync(path.join(dir, 'page.json'), 'utf8'))) {
    await fetch(`${baseUrl}/mock/theme`, { method: 'POST', body: JSON.stringify(theme) });
    await cdp.send('Page.navigate', { url: `${baseUrl}/` });
    await cdp.waitFor(`() => document.querySelectorAll('#tab-overview .grid .card').length === 5 && document.getElementById('themeTag').textContent === ${JSON.stringify(theme.name.replace(/-/g, ' '))}`);
    for (const tab of ['overview', 'requests', 'rules', 'activity', 'settings']) {
      await cdp.eval(`document.querySelector('[data-tab="${tab}"]').click()`);
      await cdp.waitFor(`() => document.querySelector('[data-tab="${tab}"].active')`);
      await cdp.eval('Promise.all(document.getAnimations().filter((a) => a.effect.getTiming().iterations !== Infinity).map((a) => a.finished.catch(() => {})))');
      const found = await cdp.eval(`(${faintTexts})()`);
      faint.push(...found.map((f) => `${theme.name}, ${tab}: ${f}`));
      const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
      fs.writeFileSync(path.join(dir, `${theme.name}--page-${tab}.png`), Buffer.from(data, 'base64'));
    }
  }
  assert.equal(faint.length, 0, `Too faint to read on the parent page:\n${faint.join('\n')}`);
  console.log('The parent page is readable in every theme.');
}

async function main() {
  const chromeBin = findChrome();
  const { server, port, recordedGrants, recordedMaintJobs, overview, reportsByKid, live, sent } = await startMockServer();
  const { cdp, cleanup } = await launchChrome(chromeBin);
  const baseUrl = `http://127.0.0.1:${port}`;

  try {
    // Counts open requests for waitFor. The page draws a reply in the same turn, so with none open it is done.
    await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: `(() => {
      const send = window.fetch.bind(window);
      window.openRequests = 0;
      window.fetch = async (...args) => {
        window.openRequests += 1;
        try {
          const reply = await send(...args);
          return new Response(await reply.text(), { status: reply.status, headers: reply.headers });
        } finally { setTimeout(() => { window.openRequests -= 1; }, 20); }
      };
    })()` });
    const idle = () => cdp.waitFor(() => true);
    const refresh = async () => {
      await cdp.eval(`document.getElementById('refreshBtn').click()`);
      await idle();
    };
    await cdp.setViewport(1280, 900);
    if (process.env.VESPER_THEMES) return await checkThemes(cdp, baseUrl, process.env.VESPER_THEMES);
    await cdp.send('Page.navigate', { url: `${baseUrl}/` });
    await cdp.waitFor(() => document.querySelectorAll('#tab-overview .grid .card').length === 5);

    // 1. Overview 1280px dark mode checks (including Open Daytime kid card)
    const ov = await cdp.eval(`(() => {
      const overflow = document.documentElement.scrollWidth - document.documentElement.clientWidth;
      const wrappedRows = Array.from(document.querySelectorAll('#tab-overview .kid-actions')).filter((row) =>
        new Set(Array.from(row.querySelectorAll('button')).map((b) => Math.round(b.getBoundingClientRect().top))).size > 1
      ).length;
      const misalignedStats = Array.from(document.querySelectorAll('#tab-overview .stats-row')).filter((sr) =>
        new Set(Array.from(sr.querySelectorAll('.stat-value')).map((v) => Math.round(v.getBoundingClientRect().top))).size > 1
      ).length;
      const kidOrder = Array.from(document.querySelectorAll('#tab-overview .grid .card .kid-name')).map((n) => n.textContent);
      const samCard = Array.from(document.querySelectorAll('#tab-overview .grid .card')).find((c) => c.querySelector('.kid-name')?.textContent === 'Sam');
      const samUnlimitedStrip = samCard?.querySelector('.unlimited-strip')?.textContent || '';
      const samHasProgress = Boolean(samCard?.querySelector('.progress-track'));
      const alexCard = Array.from(document.querySelectorAll('#tab-overview .grid .card')).find((c) => c.querySelector('.kid-name')?.textContent === 'Alex');
      const mayaCard = Array.from(document.querySelectorAll('#tab-overview .grid .card')).find((c) => c.querySelector('.kid-name')?.textContent === 'Maya');
      const zoeCard = Array.from(document.querySelectorAll('#tab-overview .grid .card')).find((c) => c.querySelector('.kid-name')?.textContent === 'Zoe');
      const alexPills = Array.from(alexCard?.querySelectorAll('.pill') || []).map((p) => p.textContent);
      const alexCooldownWarn = Boolean(Array.from(alexCard?.querySelectorAll('.pill.warn') || []).some((p) => p.textContent === 'Cooldown 20m'));
      const mayaPills = Array.from(mayaCard?.querySelectorAll('.pill') || []).map((p) => p.textContent);
      const zoePills = Array.from(zoeCard?.querySelectorAll('.pill') || []).map((p) => p.textContent);
      const zoeCooldownWarn = Boolean(Array.from(zoeCard?.querySelectorAll('.pill.warn') || []).some((p) => p.textContent === 'Cooldown 15m'));
      const reqTitles = Array.from(document.querySelectorAll('#tab-overview .card.hotp .kid-name')).map((n) => n.textContent);
      const subTitle = document.getElementById('topSub')?.textContent || '';
      return { overflow, wrappedRows, misalignedStats, kidOrder, samUnlimitedStrip, samHasProgress, alexPills, alexCooldownWarn, mayaPills, zoePills, zoeCooldownWarn, reqTitles, subTitle };
    })()`);
    assert.equal(ov.overflow, 0, 'Desktop Overview must have zero horizontal overflow');
    assert.equal(ov.wrappedRows, 0, 'All 5 child card action rows must stay on one line at 1280px');
    assert.equal(ov.misalignedStats, 0, 'All 3 stat values per child card must share one baseline');
    assert.deepEqual(ov.kidOrder, ['Leo', 'Alex', 'Maya', 'Sam', 'Zoe'], '5-kid Overview must sort locked -> active -> offline');
    assert.equal(ov.samHasProgress, false, 'Open Daytime child card must show unlimited strip instead of empty 0% progress bar');
    assert.equal(ov.samUnlimitedStrip.includes('Open Daytime') && ov.samUnlimitedStrip.includes('Games & Chat blocked') && ov.samUnlimitedStrip.includes('4 sites'), true, 'Open Daytime strip must concisely summarize blocked rules and site count');
    assert.equal(ov.alexPills.includes('Cooldown 20m'), true, 'Alex card must show approved request cooldown pill');
    assert.equal(ov.alexCooldownWarn, true, 'Alex Overview cooldown pill must use warn styling');
    assert.equal(ov.mayaPills.includes('Req Pending'), true, 'Maya card must show pending request pill');
    assert.equal(ov.zoePills.includes('Cooldown 15m'), true, 'Zoe card must show active-use cooldown pill');
    assert.equal(ov.zoeCooldownWarn, true, 'Zoe Overview cooldown pill must use warn styling');
    assert.equal(ov.reqTitles[0], 'Maya asked for +20m', 'Request card must display child display name');
    assert.equal(ov.reqTitles[1], 'Sam asked to unlock Stardew Valley (+30m)', 'App unlock request card must resolve steam:413150 to Stardew Valley');
    assert.equal(ov.subTitle, 'Guardian Console', 'Overview subheader must read Guardian Console');

    // Clicking a child's Cooldown pill navigates to Requests tab with the Request Cooldowns card
    await cdp.eval(`(() => {
      const alexCard = Array.from(document.querySelectorAll('#tab-overview .grid .card')).find((c) => c.querySelector('.kid-name')?.textContent === 'Alex');
      Array.from(alexCard.querySelectorAll('.pill')).find((p) => p.textContent === 'Cooldown 20m')?.click();
    })()`);
    await cdp.waitFor(() => document.getElementById('sec-requests-cooldowns') !== null && document.querySelector('[data-tab="requests"].active') !== null);
    const reqTabCheck = await cdp.eval(`(() => {
      const cd = document.getElementById('sec-requests-cooldowns');
      const rows = Array.from(cd?.querySelectorAll('.list-row') || []).map((r) => r.textContent);
      const warnPillCount = cd?.querySelectorAll('.list-row .pill.warn').length || 0;
      const overflow = document.documentElement.scrollWidth - document.documentElement.clientWidth;
      return {
        text: cd?.textContent || '',
        rowCount: rows.length,
        warnPillCount,
        hasAlex: rows.some((t) => t.includes('Alex') && t.includes('App unlock · Stardew Valley') && t.includes('10m before') && t.includes('Cooldown 20m')),
        hasZoe: rows.some((t) => t.includes('Zoe') && t.includes('Extra screen time') && t.includes('15m of active use') && t.includes('Cooldown 15m')),
        hasMaya: rows.some((t) => t.includes('Maya')),
        overflow,
      };
    })()`);
    assert.equal(reqTabCheck.rowCount, 2, 'Request Cooldowns must show the 2 children in approved cooldown without duplicating pending requests');
    assert.equal(reqTabCheck.warnPillCount, 2, 'Request Cooldowns rows must use amber warn pill styling');
    assert.equal(reqTabCheck.hasAlex, true, 'Request Cooldowns must display Alex app unlock cooldown with Stardew Valley label and retry window');
    assert.equal(reqTabCheck.hasZoe, true, 'Request Cooldowns must display Zoe active-use screen-time cooldown');
    assert.equal(reqTabCheck.hasMaya, false, 'Maya already appears under Pending Approvals and must not duplicate in Request Cooldowns');
    assert.equal(reqTabCheck.overflow, 0, 'Desktop Requests tab with cooldowns must have zero horizontal overflow');
    await cdp.eval(`document.querySelector('[data-tab="overview"]').click()`);
    await cdp.waitFor(() => document.querySelectorAll('#tab-overview .grid .card').length === 5);

    // Clicking +30m on an Open Daytime child with bedtime must send downtime_bypass grant
    await cdp.eval(`(() => {
      const samCard = Array.from(document.querySelectorAll('#tab-overview .grid .card')).find((c) => c.querySelector('.kid-name')?.textContent === 'Sam');
      Array.from(samCard.querySelectorAll('.kid-actions button')).find((b) => b.textContent === '+30m')?.click();
    })()`);
    await cdp.waitFor(() => document.getElementById('toast')?.textContent.includes('Extended bedtime +30m for Sam'));
    assert.equal(recordedGrants.at(-1)?.kind, 'downtime_bypass', '+30m on Open Daytime kid with bedtime must send downtime_bypass');

    // Clicking the Open Daytime strip expands inline Temporary Game & App Time drawer and grants app_unlock
    await cdp.eval(`(() => {
      const samCard = Array.from(document.querySelectorAll('#tab-overview .grid .card')).find((c) => c.querySelector('.kid-name')?.textContent === 'Sam');
      samCard.querySelector('.unlimited-strip')?.click();
    })()`);
    await cdp.waitFor(() => document.querySelector('#tab-overview .app-grant-box') !== null);
    await cdp.eval(`(() => {
      const row = Array.from(document.querySelectorAll('#tab-overview .app-grant-row')).find((r) => r.textContent.includes('All Games'));
      Array.from(row.querySelectorAll('button')).find((b) => b.textContent === '+30m')?.click();
    })()`);
    await cdp.waitFor(() => document.getElementById('toast')?.textContent.includes('Unlocked All Games (+30m) for Sam'));
    assert.equal(recordedGrants.at(-1)?.kind, 'app_unlock', 'Inline App Time +30m must send app_unlock grant');
    assert.equal(recordedGrants.at(-1)?.target, 'category:games', 'Inline All Games grant must target category:games');
    assert.equal(recordedGrants.at(-1)?.minutes, 30, 'Inline All Games grant must pass 30 minutes');

    // Clicking a specific installed game chip inside the drawer grants app_unlock for that one game
    await cdp.eval(`(() => {
      Array.from(document.querySelectorAll('#tab-overview .app-grant-box button')).find((b) => b.textContent === 'Stardew Valley +30m')?.click();
    })()`);
    await cdp.waitFor(() => document.getElementById('toast')?.textContent.includes('Unlocked Stardew Valley (+30m) for Sam'));
    assert.equal(recordedGrants.at(-1)?.kind, 'app_unlock', 'Specific game chip must send app_unlock grant');
    assert.equal(recordedGrants.at(-1)?.target, 'steam:413150', 'Stardew Valley chip must target steam:413150');

    // 2. Rules tab: the limits search, Open Daytime preset, + Block Games & Social Media and Per-Day Override
    const searchLimits = (text) => cdp.eval(`(() => {
      const search = document.getElementById('limitSearch');
      search.value = ${JSON.stringify(text)};
      search.dispatchEvent(new Event('input', { bubbles: true }));
      return document.getElementById('limitResults').textContent;
    })()`);
    await cdp.eval(`document.querySelector('[data-tab="rules"]').click()`);
    await cdp.waitFor(() => document.getElementById('sec-rules-web') !== null);
    await cdp.eval(`Array.from(document.querySelectorAll('#tab-rules button')).find((b) => b.textContent.includes('Add Day Override'))?.click()`);
    await cdp.waitFor(() => document.getElementById('sec-rules-schedule').textContent.includes('Save Day Override'));
    await cdp.eval(`Array.from(document.querySelectorAll('#sec-rules-schedule button')).find((b) => b.textContent === 'Save Day Override')?.click()`);
    await cdp.waitFor(() => document.getElementById('sec-rules-schedule').textContent.includes('Per-Day Overrides (1)'));
    const limit = (label) => cdp.eval(`document.querySelector('#sec-rules-apps button[aria-label="${label}"]').click()`);
    const alexRules = () => { const k = overview.children[0]; return { apps: k.app_rules, web: k.web_rules }; };
    const alexBefore = structuredClone(alexRules());
    await cdp.waitFor(() => document.getElementById('sec-rules-apps').textContent.includes('All Games'));
    await cdp.eval(`Array.from(document.querySelectorAll('#sec-rules-apps .limit-row')).find((r) => r.textContent.includes('youtube.com')).querySelector('button').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('Unlocked youtube.com (+30m) for Alex'));
    assert.deepEqual([recordedGrants.at(-1).kind, recordedGrants.at(-1).target], ['app_unlock', 'youtube.com'], 'a limited website is given time by its address');
    assert.match(await searchLimits('stardew'), /Stardew Valley.*Game on alex-laptop.*Follows All Games: 1h a day/);
    assert.match(await searchLimits('https://www.chess.com/play'), /chess\.com.*Website/, 'a pasted address must be offered as a website');
    assert.match(await searchLimits('nosuchgame'), /Nothing called “nosuchgame”/);
    await searchLimits('video sites');
    await limit('Block: Video sites');
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('Video sites: Blocked for Alex'));
    assert.deepEqual(alexRules().web.map((r) => [r.domain, r.action]).sort(), [['tiktok.com', 'block'], ['twitch.tv', 'block'], ['youtube.com', 'block']]);
    await cdp.eval(`document.querySelector('#toast button').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent === 'Undone');
    const plain = (rules) => rules.map(({ id, ...rule }) => rule);
    assert.deepEqual(plain(alexRules().web), plain(alexBefore.web), 'Undo must bring back the limit it replaced and remove the new ones');

    // All kids: one click limits everyone, and Undo gives each child back what they had.
    await cdp.eval(`Array.from(document.querySelectorAll('#tab-rules .kid-tabs button')).find((b) => b.textContent === 'All kids').click()`);
    await cdp.waitFor(() => document.getElementById('sec-rules-schedule') === null);
    const gamesOf = () => overview.children.map((k) => k.app_rules.filter((r) => r.match_value === 'games').map((r) => [r.action, r.daily_limit_mins ?? null]));
    const gamesBefore = gamesOf();
    await searchLimits('all games');
    await limit('30m: All Games');
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('All Games: 30m a day for all kids'));
    assert.deepEqual(gamesOf(), overview.children.map(() => [['limit', 30]]), 'each child must end up with exactly one rule');
    await cdp.eval(`document.querySelector('#toast button').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent === 'Undone');
    assert.deepEqual(gamesOf(), gamesBefore);

    // A web app runs in the browser: the search offers its website, and a limit saved on the app says so.
    const rulesBefore = overview.children[0].app_rules;
    overview.children[0].app_rules = [...rulesBefore, { id: 'webapp', child_uid: 1001, label: 'Netflix', match_type: 'desktop_id', match_value: 'Netflix', action: 'block', daily_limit_mins: null, allowed_day_mask: null, allowed_window: null }];
    await cdp.eval(`document.getElementById('refreshBtn').click()`);
    await cdp.waitFor(() => /Netflix[^]*Limit its website instead/.test(document.getElementById('sec-rules-apps').innerText));
    overview.children[0].app_rules = rulesBefore;
    await cdp.eval(`document.getElementById('refreshBtn').click()`);
    await cdp.waitFor(() => !document.getElementById('sec-rules-apps').innerText.includes('Limit its website instead'));
    await searchLimits('netflix');
    assert.deepEqual(await cdp.eval(`Array.from(document.querySelectorAll('#limitResults .kid-sub')).map((d) => d.textContent)`), ['Website, netflix.com']);
    await searchLimits('');

    // Fun time: one click adds a game or website, and weekdays and weekends have their own amounts.
    const funTime = () => cdp.eval(`document.getElementById('funTime')?.innerText || ''`);
    await cdp.eval(`Array.from(document.querySelectorAll('#tab-rules .kid-tabs button')).find((b) => b.textContent.includes('Alex')).click()`);
    await cdp.waitFor(() => document.getElementById('sec-rules-schedule') !== null);
    assert.equal(await funTime(), '');
    for (const name of ['All Games', 'youtube.com']) {
      await searchLimits(name);
      await limit(`Fun time: ${name === 'youtube.com' ? 'YouTube' : name}`);
      await cdp.waitFor(new Function(`return document.getElementById('funTime')?.textContent.includes('${name} ×')`));
    }
    assert.deepEqual([...alexRules().apps, ...alexRules().web].filter((r) => r.action === 'limit').map((r) => [r.label || r.domain, r.daily_limit_mins]), [['All Games', null], ['youtube.com', null]]);
    await cdp.eval(`document.querySelector('[aria-label="Weekends: 1h 30m"]').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('Fun time on weekends: 1h 30m for Alex'));
    assert.deepEqual(overview.children[0].status.fun_time, { weekday_mins: 60, weekend_mins: 90 });
    await cdp.eval(`document.querySelector('#toast button').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent === 'Undone');
    assert.deepEqual(overview.children[0].status.fun_time, { weekday_mins: 60, weekend_mins: 120 });
    await cdp.eval(`document.querySelector('[aria-label="Remove youtube.com from Fun time"]').click()`);
    await cdp.waitFor(() => !document.getElementById('funTime').textContent.includes('youtube.com'));
    Object.assign(overview.children[0], { app_rules: alexBefore.apps, web_rules: alexBefore.web });

    // Bedtime log-out is saved by its own switch, with its warning beside it, and never with the schedule.
    const logout = () => cdp.eval(`(() => { const box = document.getElementById('bedtimeLogout'); return { on: box.querySelector('input').checked, text: box.textContent }; })()`);
    assert.equal((await logout()).on, false);
    assert.match((await logout()).text, /Unsaved work is lost\..*alex-laptop needs a Vesper update first/);
    await cdp.eval(`document.querySelector('#bedtimeLogout input').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('Alex will be logged out at bedtime'));
    assert.deepEqual(overview.children.map((k) => Boolean(k.status.bedtime_logout)), overview.children.map((k) => k.status.child.username === 'alex'));
    assert.equal((await logout()).on, true);
    await cdp.eval(`document.querySelector('#bedtimeLogout input').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes("Alex's screen will lock at bedtime"));
    assert.equal(overview.children[0].status.bedtime_logout, false);

    // Stopping sign-ins at bedtime is offered only where a computer of the child's can do it safely.
    const noLogin = () => cdp.eval(`(() => { const box = document.getElementById('bedtimeNoLogin'); return { on: box.querySelector('input')?.checked ?? null, text: box.textContent }; })()`);
    const laptop = overview.sync.devices[0];
    const reload = async (login_gate, admin, text) => {
      laptop.login_gate = login_gate;
      laptop.local_users[0].admin = admin;
      await cdp.eval(`document.getElementById('refreshBtn').click()`);
      await cdp.waitFor(`() => document.getElementById('bedtimeNoLogin').textContent.includes(${JSON.stringify(text)})`);
      return noLogin();
    };
    assert.equal((await noLogin()).on, null);
    assert.match((await noLogin()).text, /isn't available yet.*alex-laptop: needs a Vesper update first/);
    assert.equal((await reload('untested', false, "weren't tested on its system")).on, null);
    assert.equal((await reload('off', true, 'is an administrator there')).on, null);
    assert.equal((await reload('off', false, 'Stop Alex signing in at bedtime')).on, false);
    await cdp.eval(`document.querySelector('#bedtimeNoLogin input').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes("Alex can't sign in at bedtime"));
    assert.deepEqual(overview.children.map((k) => Boolean(k.status.bedtime_no_login)), overview.children.map((k) => k.status.child.username === 'alex'));
    assert.match((await noLogin()).text, /alex-laptop: not on yet/);
    overview.children[0].status.bedtime_no_login = false;

    // Switch to Maya and apply Open Daytime (Bedtime Only) + 1-click Block Games & Social Media
    await cdp.eval(`Array.from(document.querySelectorAll('#tab-rules .kid-tabs button')).find((b) => b.textContent.includes('Maya'))?.click()`);
    await cdp.waitFor(() => document.querySelector('#tab-rules .kid-tabs button.selected')?.textContent.includes('Maya'));
    await cdp.eval(`Array.from(document.querySelectorAll('#sec-rules-schedule button')).find((b) => b.textContent.includes('Open Daytime'))?.click()`);
    await cdp.eval(`Array.from(document.querySelectorAll('#sec-rules-schedule button')).find((b) => b.textContent === 'Save Schedule')?.click()`);
    await cdp.waitFor(() => document.getElementById('sec-rules-schedule').textContent.includes('Open daytime active'));
    const mayaSaved = overview.children.find((k) => k.status.child.username === 'maya');
    assert.equal(mayaSaved.schedules[0].daily_limit_mins, null, 'Open Daytime preset must save null weekday daily_limit_mins');
    assert.equal(mayaSaved.schedules[0].allowed_windows.length, 1, 'Open Daytime preset must keep bedtime allowed_windows enforced');
    await cdp.eval(`Array.from(document.querySelectorAll('#sec-rules-schedule button')).find((b) => b.textContent.includes('Block Games & Social Media'))?.click()`);
    await cdp.waitFor(() => document.getElementById('sec-rules-schedule').textContent.includes('Games & Social Guarded'));
    assert.equal(mayaSaved.app_rules.some((r) => r.match_value === 'games' && r.action === 'block'), true, '1-click helper must block All Games');
    assert.equal(mayaSaved.app_rules.some((r) => r.match_value === 'chat' && r.action === 'block'), true, '1-click helper must block Chat & Social Apps');
    assert.equal(mayaSaved.web_rules.some((r) => r.domain === 'instagram.com' && r.action === 'block'), true, '1-click helper must ban social media domains');

    // Saving the schedule form keeps the rows, windows and unlimited days it does not edit.
    const redrawSchedule = async (trigger) => {
      await cdp.eval(`document.getElementById('sec-rules-schedule').dataset.old = '1'; ${trigger}`);
      await cdp.waitFor(() => document.getElementById('sec-rules-schedule') && !document.getElementById('sec-rules-schedule').dataset.old);
    };
    const saveScheduleOf = async (schedules) => {
      mayaSaved.schedules = schedules;
      await redrawSchedule(`document.getElementById('refreshBtn').click()`);
      const shown = await cdp.eval(`document.getElementById('sec-rules-schedule').textContent`);
      await redrawSchedule(`Array.from(document.querySelectorAll('#sec-rules-schedule button')).find((b) => b.textContent === 'Save Schedule').click()`);
      assert.notEqual(mayaSaved.schedules, schedules, 'Save Schedule must reach the Hub');
      return { shown, saved: [...mayaSaved.schedules].sort((x, y) => x.day_mask - y.day_mask) };
    };
    const hours = (start, end) => ({ start: `${start}:00`, end: `${end}:00` });
    const split = [
      { day_mask: 0b0011111, daily_limit_mins: 120, allowed_windows: [hours('07:00', '08:00'), hours('15:00', '20:30')] },
      { day_mask: 0b1100000, daily_limit_mins: 180, allowed_windows: [] },
    ];
    const splitSave = await saveScheduleOf(split);
    assert.deepEqual(splitSave.saved, split, 'Saving must keep a second allowed window, and must not add hours to an unrestricted weekend');
    assert.match(splitSave.shown, /15:00–20:30/, 'the second window must be visible');
    const monWedFri = [
      { day_mask: 0b0010101, daily_limit_mins: 60, allowed_windows: [hours('16:00', '19:00')] },
      { day_mask: 0b1110000, daily_limit_mins: 240, allowed_windows: [] },
    ];
    const mwfSave = await saveScheduleOf(monWedFri);
    assert.deepEqual(mwfSave.saved, monWedFri, 'Saving must not stretch a Mon/Wed/Fri rule over every weekday, or outrank a Fri–Sun rule');
    assert.match(mwfSave.shown, /Mon, Wed, Fri/);
    const everyDay = [{ day_mask: 0b1111111, daily_limit_mins: 90, allowed_windows: [hours('08:00', '20:00')] }];
    assert.deepEqual((await saveScheduleOf(everyDay)).saved, [31, 96].map((day_mask) => ({ ...everyDay[0], day_mask })), 'an every-day rule fills both halves of the form');

    // Unsaved edits survive a live update from the Hub and opening the day override form.
    const weekdayMins = `document.querySelector('#sec-rules-schedule input[type=number]')`;
    await cdp.eval(`(() => { const i = ${weekdayMins}; i.focus(); i.value = '77'; i.dispatchEvent(new Event('input', { bubbles: true })); i.blur(); })()`);
    const liveUpdate = async () => {
      const readsBefore = live.overviewReads;
      for (const stream of live.streams) stream.write(`event: vesper\ndata: ${JSON.stringify({ event: 'status_changed', username: 'maya' })}\n\n`);
      for (let i = 0; i < 100 && live.overviewReads === readsBefore; i++) await new Promise((r) => setTimeout(r, 30));
      await new Promise((r) => setTimeout(r, 200));
    };
    await liveUpdate();
    assert.equal(await cdp.eval(`${weekdayMins}.value`), '77', 'a live update must not reset a rule being edited');
    await cdp.eval(`Array.from(document.querySelectorAll('#sec-rules-schedule button')).find((b) => b.textContent === '+ Add Day Override').click()`);
    assert.equal(await cdp.eval(`${weekdayMins}.value`), '77', 'opening the day override form must not reset the schedule');
    await redrawSchedule(`Array.from(document.querySelectorAll('#sec-rules-schedule button')).find((b) => b.textContent === 'Save Schedule').click()`);
    assert.equal(mayaSaved.schedules[0].daily_limit_mins, 77);

    // Hours that aren't saved yet stay as typed when another change on the page is saved, and are saved afterwards.
    const hoursShown = () => cdp.eval(`Array.from(document.querySelectorAll('#sec-rules-schedule .form-grid input, #sec-rules-schedule .check-row input')).slice(0, 7).map((i) => i.type === 'checkbox' ? i.checked : i.value)`);
    const clickIn = (id, label) => `Array.from(document.querySelectorAll('#${id} button')).find((b) => b.textContent.includes('${label}')).click()`;
    mayaSaved.schedules = split;
    await redrawSchedule(`document.getElementById('refreshBtn').click()`);
    const savedHours = await hoursShown();
    await cdp.eval(clickIn('sec-rules-schedule', 'Open Daytime'));
    await cdp.eval(`(() => { const i = document.querySelectorAll('#sec-rules-schedule input[type=time]')[1]; i.value = '19:45'; i.dispatchEvent(new Event('input', { bubbles: true })); })()`);
    const typedHours = await hoursShown();
    assert.notDeepEqual(typedHours, savedHours);
    const setYouTube = (label) => redrawSchedule(`(() => { const s = document.getElementById('limitSearch'); s.value = 'youtube.com'; s.dispatchEvent(new Event('input', { bubbles: true })); ${clickIn('limitResults', label)}; })()`);
    await setYouTube('Fun time');
    assert.deepEqual(await hoursShown(), typedHours, 'clicking Fun time must not reset the unsaved hours');
    assert.deepEqual(mayaSaved.schedules, split, 'and must not save them');
    await liveUpdate();
    assert.deepEqual(await hoursShown(), typedHours, 'nor may a live update after it');
    await redrawSchedule(clickIn('sec-rules-schedule', 'Save Schedule'));
    assert.deepEqual(mayaSaved.schedules.map((r) => [r.daily_limit_mins, r.allowed_windows.map((w) => w.end.slice(0, 5))]), [[null, ['19:45']], [null, ['21:30']]]);
    // Leaving the page gives them up, so hours that were never saved don't come back later looking saved.
    await cdp.eval(clickIn('sec-rules-schedule', 'Open Daytime'));
    await cdp.eval(`document.querySelector('.nav-btn[data-tab="overview"]').click()`);
    mayaSaved.schedules = split;
    await cdp.eval(`document.getElementById('refreshBtn').click()`);
    await cdp.eval(`document.querySelector('.nav-btn[data-tab="rules"]').click()`);
    await cdp.waitFor(() => /15:00–20:30/.test(document.getElementById('sec-rules-schedule').textContent));
    assert.deepEqual(await hoursShown(), savedHours);
    const dnsChoice = () => cdp.eval(`document.querySelector('.provider-btn.selected .provider-title').textContent`);
    const savedDns = await dnsChoice();
    await cdp.eval(`document.querySelectorAll('.provider-btn:not(.selected)')[0].click()`);
    const pickedDns = await dnsChoice();
    assert.notEqual(pickedDns, savedDns);
    await liveUpdate();
    assert.equal(await dnsChoice(), pickedDns, 'a live update must not reset a DNS provider being chosen');
    await redrawSchedule(`document.getElementById('refreshBtn').click()`);

    // Limits show a quick +30m unlock button on blocked/limited rules
    const hasQuickAppUnlock = await cdp.eval(`(() => {
      const row = Array.from(document.querySelectorAll('#sec-rules-apps .list-row')).find((r) => r.textContent.includes('All Games'));
      return Boolean(row && Array.from(row.querySelectorAll('button')).some((b) => b.textContent === '+30m'));
    })()`);
    assert.equal(hasQuickAppUnlock, true, 'Limits must include a quick +30m unlock button on blocked/limited rules');
    const hasPrivateDnsInput = await cdp.eval(`document.getElementById('sec-rules-web').textContent.includes('Private DNS / DoT hostname')`);
    assert.equal(hasPrivateDnsInput, true, 'Rules -> 04 DNS must include Private DNS / DoT hostname field for tablets');
    // Select Alex back before Activity tab checks
    await cdp.eval(`Array.from(document.querySelectorAll('#tab-rules .kid-tabs button')).find((b) => b.textContent.includes('Alex'))?.click()`);
    await cdp.waitFor(() => document.querySelector('#tab-rules .kid-tabs button.selected')?.textContent.includes('Alex'));

    // 3. Activity tab: defaults to All (5) combined view, then filters to individual child & preserves hash deep links
    await cdp.eval(`document.querySelector('[data-tab="activity"]').click()`);
    await cdp.waitFor(() => document.querySelector('#tab-activity .kid-breakdown') !== null);
    const allActCheck = await cdp.eval(`(() => {
      const root = document.getElementById('tab-activity');
      const selectedChip = root.querySelector('.kid-tabs button.selected')?.getAttribute('data-kid');
      const breakdownRows = Array.from(root.querySelectorAll('.kid-break-row .kid-break-name')).map((el) => el.textContent);
      const hasBudgetLine = Boolean(root.querySelector('.bar-budget-line'));
      const csvHref = root.querySelector('a[download]')?.getAttribute('href') || '';
      const appsText = document.getElementById('sec-activity-apps')?.textContent || '';
      const ytBlock = Array.from(document.querySelectorAll('#sec-activity-web .web-domain-block')).find((b) => b.textContent.includes('youtube.com'));
      const ytHasPerChild = Boolean(ytBlock && ytBlock.textContent.includes('Per-child (3)'));
      const khanBlock = Array.from(document.querySelectorAll('#sec-activity-web .web-domain-block')).find((b) => b.textContent.includes('khanacademy.org'));
      const khanHasDirectBan = Boolean(khanBlock && Array.from(khanBlock.querySelectorAll('button')).some((b) => b.textContent === 'Ban'));
      const auditText = document.getElementById('sec-activity-audit')?.textContent || '';
      const overflow = document.documentElement.scrollWidth - document.documentElement.clientWidth;
      return {
        selectedChip,
        breakdownCount: breakdownRows.length,
        hasBudgetLine,
        csvHref,
        appsHasMultiKids: appsText.includes('Stardew Valley') && appsText.includes('Krita') && appsText.includes('VS Code'),
        ytHasPerChild,
        khanHasDirectBan,
        auditHasAllEvents: auditText.includes('Time Requested') && auditText.includes('Request Rate-Limited') && auditText.includes('App Blocked') && auditText.includes('Household Resumed'),
        overflow,
      };
    })()`);
    assert.equal(allActCheck.selectedChip, 'all', 'Activity tab must default to All kids selected');
    assert.equal(allActCheck.breakdownCount, 5, 'All-kids Activity must show 7-day breakdown for all 5 children');
    assert.equal(allActCheck.hasBudgetLine, false, 'All-kids combined chart must not display a single-kid budget line');
    assert.equal(allActCheck.csvHref, '/api/activity/report.csv?days=7', 'All-kids Export CSV must point to combined CSV endpoint');
    assert.equal(allActCheck.appsHasMultiKids, true, 'All-kids Apps & Games must combine app usage across children');
    assert.equal(allActCheck.ytHasPerChild, true, 'Shared website visited by multiple kids must offer Per-child drawer');
    assert.equal(allActCheck.khanHasDirectBan, true, 'Single-kid website in All view must offer direct 1-click controls');
    assert.equal(allActCheck.auditHasAllEvents, true, 'All-kids Audit Trail must display all household and per-kid events');
    assert.equal(allActCheck.overflow, 0, 'Desktop All-kids Activity must have zero horizontal overflow');

    // Expand shared youtube.com drawer and ban youtube.com specifically for Maya (leaving Alex & Sam rules intact)
    const alexYtBefore = overview.children.find((k) => k.status.child.username === 'alex').web_rules.find((r) => r.domain === 'youtube.com')?.action;
    const samYtBefore = overview.children.find((k) => k.status.child.username === 'sam').web_rules.find((r) => r.domain === 'youtube.com')?.action;
    await cdp.eval(`(() => {
      const ytBlock = Array.from(document.querySelectorAll('#sec-activity-web .web-domain-block')).find((b) => b.textContent.includes('youtube.com'));
      Array.from(ytBlock.querySelectorAll('button')).find((b) => b.textContent.includes('Per-child'))?.click();
    })()`);
    await cdp.waitFor(() => document.querySelector('#sec-activity-web .web-url-drawer')?.textContent.includes('Per-Child Rules'));
    await cdp.eval(`(() => {
      const rows = Array.from(document.querySelectorAll('#sec-activity-web .web-url-drawer .list-row'));
      const mayaRow = rows.find((r) => r.querySelector('.kid-tag')?.textContent === 'Maya' && Array.from(r.querySelectorAll('button')).some((b) => b.textContent === 'Ban'));
      Array.from(mayaRow.querySelectorAll('button')).find((b) => b.textContent === 'Ban')?.click();
    })()`);
    await cdp.waitFor(() => document.getElementById('toast')?.textContent.includes('Banned youtube.com for Maya'));
    assert.equal(overview.children.find((k) => k.status.child.username === 'maya').web_rules.some((r) => r.domain === 'youtube.com' && r.action === 'block'), true, 'Drawer Ban must update Maya web_rules');
    assert.equal(overview.children.find((k) => k.status.child.username === 'alex').web_rules.find((r) => r.domain === 'youtube.com')?.action, alexYtBefore, 'Drawer Ban for Maya must leave Alex rule untouched');
    assert.equal(overview.children.find((k) => k.status.child.username === 'sam').web_rules.find((r) => r.domain === 'youtube.com')?.action, samYtBefore, 'Drawer Ban for Maya must leave Sam rule untouched');

    // Switch to Recent URLs in All view and verify child-labeled URLs
    await cdp.eval(`Array.from(document.querySelectorAll('#sec-activity-web .audit-filters button')).find((b) => b.textContent.startsWith('Recent URLs'))?.click()`);
    await cdp.waitFor(() => document.getElementById('sec-activity-web').textContent.includes('Digital Painting Tips'));
    const urlsAllCheck = await cdp.eval(`(() => {
      const tags = Array.from(document.querySelectorAll('#sec-activity-web .kid-tag')).map((el) => el.textContent);
      return tags.includes('Alex') && tags.includes('Maya') && tags.includes('Sam');
    })()`);
    assert.equal(urlsAllCheck, true, 'All-kids Recent URLs must label visits with child tags');

    // Filter down to Alex: each bar is judged by that day's own budget, and drawn against it.
    const weekdayBit = (iso) => 1 << ((new Date(`${iso}T12:00:00`).getDay() + 6) % 7);
    const alexKid = overview.children.find((k) => k.status.child.username === 'alex');
    const alexBars = reportsByKid.alex.report.days;
    const yesterday = weekdayBit(alexBars[5].date);
    alexKid.schedules = [[0b0011111, 120], [0b1100000, 60], [yesterday, 240]].map(([day_mask, daily_limit_mins]) => ({ day_mask, daily_limit_mins, allowed_windows: [] }));
    const budgetMins = (d) => (weekdayBit(d.date) === yesterday ? 240 : weekdayBit(d.date) & 0b1100000 ? 60 : 120);
    await cdp.eval(`document.getElementById('refreshBtn').click(); document.querySelector('#tab-activity .kid-tabs button[data-kid="alex"]')?.click()`);
    await cdp.waitFor(() => Array.from(document.querySelectorAll('#tab-activity .bar-budget-line')).some((l) => l.textContent === '4h 00m'));
    const chartCheck = await cdp.eval(`(() => {
      const lines = Array.from(document.querySelectorAll('.bar-budget-line')).map((l) => l.getBoundingClientRect());
      const bars = Array.from(document.querySelectorAll('.bar-col')).map((c) => {
        const r = c.querySelector('.bar-fill').getBoundingClientRect();
        const line = lines.find((l) => l.left <= r.left + r.width / 2 && l.right >= r.left + r.width / 2);
        return { over: c.classList.contains('is-over'), aboveLine: line ? line.top - r.top > 1 : null };
      });
      const auditText = document.getElementById('sec-activity-audit')?.textContent || '';
      return {
        bars,
        hasBlocked: document.getElementById('tab-activity').textContent.includes('Unblock'),
        selectedChip: document.querySelector('#tab-activity .kid-tabs button.selected')?.getAttribute('data-kid'),
        hash: window.location.hash,
        auditScopedToAlex: auditText.includes('App Blocked') && !auditText.includes('Household Resumed'),
      };
    })()`);
    assert.equal(chartCheck.selectedChip, 'alex', 'Selecting Alex pill must filter Activity to Alex');
    assert.equal(chartCheck.hash, '#activity/alex', 'Selecting Alex pill must update hash to #activity/alex');
    const overBudget = alexBars.map((d) => d.active_secs > budgetMins(d) * 60);
    assert.deepEqual(chartCheck.bars, overBudget.map((over) => ({ over, aboveLine: over })), 'Weekend and override days must use their own budget, not the weekday one');
    assert.equal(chartCheck.hasBlocked, true, 'Apps & Games must show Unblock control for blocked apps');
    assert.equal(chartCheck.auditScopedToAlex, true, 'Single-kid Activity must scope Audit Trail to the selected child');

    // Deep links: #activity/maya/websites and #activity/all/security
    await cdp.eval(`window.location.hash = '#activity/maya/websites'`);
    await cdp.waitFor(() => document.querySelector('#tab-activity .kid-tabs button.selected')?.getAttribute('data-kid') === 'maya');
    const mayaDeepCheck = await cdp.eval(`(() => {
      const txt = document.getElementById('sec-activity-web')?.textContent || '';
      return txt.includes('khanacademy.org') && !txt.includes('pbskids.org');
    })()`);
    assert.equal(mayaDeepCheck, true, 'Hash deep link #activity/maya/websites must filter directly to Maya websites');

    await cdp.eval(`window.location.hash = '#activity/all/security'`);
    await cdp.waitFor(() => document.querySelector('#tab-activity .kid-tabs button.selected')?.getAttribute('data-kid') === 'all');
    const secDeepCheck = await cdp.eval(`(() => {
      const selCat = document.querySelector('#sec-activity-audit .audit-filters button.selected')?.textContent || '';
      const txt = document.getElementById('sec-activity-audit')?.textContent || '';
      return selCat.startsWith('Security') && txt.includes('Failed Parent PIN');
    })()`);
    assert.equal(secDeepCheck, true, 'Hash deep link #activity/all/security must show All kids security events');

    // 4. Setup tab: 01-08 numbering, OUTDATED Spoke accent button, Quiet Hours, 08 Local AI
    await cdp.eval(`document.querySelector('[data-tab="settings"]').click()`);
    await cdp.waitFor(() => document.getElementById('sec-settings-local_ai') !== null);
    await cdp.eval(`document.querySelector('#sec-settings-local_ai .collapse-head')?.click()`);
    await cdp.waitFor(() => (document.getElementById('sec-settings-local_ai')?.textContent || '').includes('Works on alex-laptop.'));
    const clickAi = (label) => cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-local_ai button')).find((b) => b.textContent === '${label}').click()`);
    assert.equal(await cdp.eval(`document.querySelectorAll('#sec-settings-local_ai select').length`), 0, 'model and app choices stay under Advanced');
    await clickAi('Advanced');
    const setupCheck = await cdp.eval(`(() => {
      const txt = document.getElementById('tab-settings').textContent;
      const sections = ['01', '02', '03', '04', '05', '06', '07', '08'].every((n) => txt.includes(n));
      const mayaRow = Array.from(document.querySelectorAll('#sec-settings-maint .list-row')).find((r) => r.textContent.includes('maya-desktop'));
      const outdatedHot = Boolean(mayaRow && Array.from(mayaRow.querySelectorAll('button')).some((b) => b.textContent === 'Update Now' && b.classList.contains('hot')));
      const mayaHasReboot = Boolean(mayaRow && Array.from(mayaRow.querySelectorAll('button')).some((b) => b.textContent === 'Reboot'));
      const nixRow = Array.from(document.querySelectorAll('#sec-settings-maint .list-row')).find((r) => r.textContent.includes('hub-server'));
      const nixButtons = nixRow ? Array.from(nixRow.querySelectorAll('button')).map((b) => b.textContent) : [];
      const nixDeclarative = Boolean(nixRow && nixRow.textContent.includes('NixOS (declarative)') && nixRow.textContent.includes('Declarative') && !nixButtons.includes('Update Now') && !nixButtons.includes('Check') && !nixButtons.includes('Reboot'));
      const androidRow = Array.from(document.querySelectorAll('#sec-settings-maint .list-row')).find((r) => r.textContent.includes('leo-tablet'));
      const androidButtons = androidRow ? Array.from(androidRow.querySelectorAll('button')).map((b) => b.textContent) : [];
      const androidSelfManaged = Boolean(androidRow && androidRow.textContent.includes('Android (app self-updates)') && !androidButtons.includes('Update Now') && !androidButtons.includes('Check') && !androidButtons.includes('Reboot'));
      const offlineRow = Array.from(document.querySelectorAll('#sec-settings-maint .list-row')).find((r) => r.textContent.includes('alex-laptop'));
      const restartNote = 'The tray still runs v0.10.9. Restart this computer to finish the update to v0.11.0.';
      const oldTray = [mayaRow, offlineRow].map((r) => Boolean(r?.textContent.includes(restartNote)));
      const showsOffline = Boolean(offlineRow && offlineRow.textContent.includes('offline'));
      const targetOpts = Array.from(document.querySelectorAll('#sec-settings-maint select')[0]?.options || []).map((o) => o.value);
      const nixExcludedFromPkgSelect = !targetOpts.includes('hub-server') && !targetOpts.includes('leo-tablet') && targetOpts.includes('maya-desktop');
      const hasQuietPill = txt.includes('Quiet 21:30–07:00');
      const localAiTxt = document.getElementById('sec-settings-local_ai')?.textContent || '';
      const hasLocalAiHost = localAiTxt.includes('dad-spark') && localAiTxt.includes('Qwen3.8 27B') && localAiTxt.includes('Allow OMP --auto-approve');
      return { sections, oldTray, outdatedHot, mayaHasReboot, nixDeclarative, androidSelfManaged, showsOffline, nixExcludedFromPkgSelect, hasQuietPill, hasLocalAiHost };
    })()`);
    assert.equal(setupCheck.sections, true, 'Setup must show unified 01-08 section numbers');
    assert.equal(setupCheck.outdatedHot, true, 'A Spoke behind the Hub must highlight Update Now, even when the last release check is older');
    assert.deepEqual(setupCheck.oldTray, [true, false], 'An online computer with an old tray running asks for a restart; an offline one starts the new tray anyway');
    assert.equal(setupCheck.mayaHasReboot, true, 'Non-declarative Spoke must still show Reboot button');
    assert.equal(setupCheck.nixDeclarative, true, 'NixOS host must display NixOS (declarative) with Declarative pill and no Check, Update Now, or Reboot buttons');
    assert.equal(setupCheck.androidSelfManaged, true, 'Android Spoke must display Android (app self-updates) with no Linux maintenance buttons');
    assert.equal(setupCheck.showsOffline, true, 'Offline Spoke must display offline indicator in System Maintenance');
    assert.equal(setupCheck.nixExcludedFromPkgSelect, true, 'Declarative NixOS and Android devices must be excluded from imperative Linux package target dropdown');
    assert.equal(setupCheck.hasQuietPill, true, '06 Alerts must display configured quiet hours summary');
    assert.equal(setupCheck.hasLocalAiHost, true, '08 Local AI must show published host, models, and omp auto-approve option');
    // Update Now updates only Vesper; the full system update is a separate, named button.
    const clickMaya = (label) => cdp.eval(`(() => {
      const row = Array.from(document.querySelectorAll('#sec-settings-maint .list-row')).find((r) => r.textContent.includes('maya-desktop'));
      Array.from(row.querySelectorAll('button')).find((b) => b.textContent === '${label}')?.click();
    })()`);
    await clickMaya('Update Now');
    await cdp.waitFor(() => document.getElementById('toast')?.textContent.includes('Queued Vesper update on maya-desktop'));
    assert.deepEqual(recordedMaintJobs.at(-1), { device_id: 'maya-desktop', action: 'install_package', source: 'system', package_name: 'vesper' });
    await clickMaya('Full System Update');
    await cdp.waitFor(() => document.getElementById('toast')?.textContent.includes('Queued full system update on maya-desktop'));
    assert.equal(recordedMaintJobs.at(-1).action, 'system_update');

    // An update that waits for a blocked child says so, and goes out anyway only after a second click.
    const mayaDevice = overview.maint.devices.find((d) => d.device_id === 'maya-desktop');
    const mayaRowText = () => cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-maint .list-row')).find((r) => r.textContent.includes('maya-desktop')).textContent`);
    const showMaya = async (job) => {
      mayaDevice.active_job_id = job ? job.id : null;
      overview.maint.jobs = job ? [job] : [];
      const reads = live.overviewReads;
      for (const stream of live.streams) stream.write(`event: vesper\ndata: ${JSON.stringify({ event: 'status_changed', username: 'maya' })}\n\n`);
      for (let i = 0; i < 100 && live.overviewReads === reads; i++) await new Promise((r) => setTimeout(r, 30));
    };
    const waitingJob = { id: 'job-w', device_id: 'maya-desktop', device_name: 'maya-desktop', action: 'install_package', source: 'system', package_name: 'vesper', requested_by: 'jordan', status: 'queued', log_tail: '', created_at: new Date().toISOString() };
    await showMaya(waitingJob);
    await cdp.waitFor(() => document.getElementById('sec-settings-maint').textContent.includes('Running…'));
    assert.doesNotMatch(await mayaRowText(), /waits until|Send Now/, 'an update that is not held back only runs');
    await showMaya({ ...waitingJob, waits_for: { child: 'Maya', until: new Date(Date.now() + 5 * 3600e3).toISOString() } });
    await cdp.waitFor(() => document.getElementById('sec-settings-maint').textContent.includes('The update waits until Maya may use the computer or signs out (until '));
    const sentBefore = recordedMaintJobs.length;
    await clickMaya('Send Now');
    await cdp.waitFor(() => document.getElementById('sec-settings-maint').textContent.includes('Confirm Send'));
    assert.equal(recordedMaintJobs.length, sentBefore, 'one click only asks');
    await clickMaya('Confirm Send');
    await cdp.waitFor(() => document.getElementById('toast')?.textContent.includes('Sending the update to maya-desktop'));
    assert.deepEqual(recordedMaintJobs.at(-1), ['job-w', 'now']);
    await showMaya(null);
    await cdp.waitFor(() => !document.getElementById('sec-settings-maint').textContent.includes('waits until Maya'));

    // A Hub in Docker can't update itself, so the page shows the command, and no button that would fail.
    const hubDevice = overview.maint.devices.find((d) => d.device_id === 'hub-server'), nixHub = { ...hubDevice };
    Object.assign(hubDevice, { distro: 'debian', pkg_manager: 'docker' });
    await showMaya(null);
    await cdp.waitFor(() => document.getElementById('sec-settings-maint').textContent.includes('docker compose pull && docker compose up -d --wait'));
    assert.deepEqual(await cdp.eval(`Array.from(Array.from(document.querySelectorAll('#sec-settings-maint .list-row')).find((r) => r.textContent.includes('hub-server')).querySelectorAll('button')).map((b) => b.textContent)`), ['Copy']);
    const topButtons = () => cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-maint .sub-box .card-head button')).map((b) => b.textContent)`);
    assert.ok((await topButtons()).includes('Update maya-desktop'), 'beside a Hub in Docker, the button names what it updates');
    Object.assign(hubDevice, nixHub);
    await showMaya(null);
    await cdp.eval(`(() => {
      const mayaAiRow = Array.from(document.querySelectorAll('#sec-settings-local_ai .list-row')).find((r) => r.textContent.includes('Maya'));
      mayaAiRow.querySelector('input[role=switch]').click();
    })()`);
    // One switch turns a child on, and a laptop that Tailscale blocks shows the exact rule to add.
    await cdp.waitFor(() => (document.getElementById('sec-settings-local_ai')?.textContent || '').includes('{"src": ["100.64.0.8"], "dst": ["100.64.0.7"], "ip": ["tcp:443"]},'));
    assert.equal(overview.local_ai.children[1].policy.enabled, true);

    // An empty model list means "all models" to the Hub, so unticking every model must not be saved as one.
    const alexEntry = overview.local_ai.children.find((c) => c.username === 'alex');
    const savedAiHost = overview.local_ai.host;
    await cdp.eval(`(() => {
      const row = document.querySelector('[data-ai-advanced=alex]');
      row.querySelectorAll('input[type=checkbox]').forEach((b) => { b.checked = false; });
      Array.from(row.querySelectorAll('button')).find((b) => b.textContent === 'Save Model & Harness Settings').click();
    })()`);
    await cdp.waitFor(() => document.getElementById('toast')?.textContent.includes('Tick at least one model'));
    assert.deepEqual(alexEntry.policy, { enabled: true, allowed_recipes: ['qwen3.8-27b-gufo'], preferred_harness: 'auto', omp_auto_approve: false });

    // A child who had the key and is turned off may have saved a copy, which keeps working until the key changes.
    overview.local_ai.key_holders = [{ username: 'alex', display_name: 'Alex', host: 'dad-spark' }, { username: 'maya', display_name: 'Maya', host: 'dad-spark' }];
    const aiText = () => cdp.eval(`document.getElementById('sec-settings-local_ai')?.textContent || ''`);
    const flipAi = (name) => cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-local_ai .list-row')).find((r) => r.textContent.includes('${name}')).querySelector('input[role=switch]').click()`);
    await refresh();
    await cdp.waitFor(() => document.querySelector('[data-ai-advanced=alex]') !== null);
    assert.equal(await cdp.eval(`document.querySelector('[data-ai-saved-key]')`), null, 'children still allowed need no warning');
    assert.equal((await aiText()).match(/copied the key|keeps working/g), null, 'the old Advanced note is gone');
    await flipAi('Alex');
    await cdp.waitFor(() => document.getElementById('toast')?.textContent.includes('Local AI is off for Alex. A copy of the key Alex saved keeps working until the key is changed.'));
    await cdp.waitFor(() => (document.querySelector('[data-ai-saved-key]')?.textContent || '').startsWith('Alex had the key'));
    // With nobody on and nothing shared, Advanced is hidden, and the warning and how to change the key still show.
    overview.local_ai.host = null;
    await flipAi('Maya');
    await cdp.waitFor(() => (document.querySelector('[data-ai-saved-key]')?.textContent || '').startsWith('Alex, Maya had the key'));
    assert.equal(await cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-local_ai button')).some((b) => b.textContent === 'Advanced')`), false);
    assert.match(await cdp.eval(`document.querySelector('[data-ai-saved-key]').textContent`), /replace ~\/\.config\/omarchy\/agent-local\/key on dad-spark and restart the model there/);
    // Each computer's key is changed on that computer.
    overview.local_ai.key_holders[1].host = 'mom-desk';
    await refresh();
    await cdp.waitFor(() => document.querySelectorAll('[data-ai-saved-key]').length === 2);
    assert.match(await cdp.eval(`document.querySelectorAll('[data-ai-saved-key]')[1].textContent`), /^Maya had the key to mom-desk's model.*on mom-desk and restart/);
    // Older Hubs send no list, and nothing is shown.
    delete overview.local_ai.key_holders;
    await refresh();
    await cdp.waitFor(() => document.querySelector('[data-ai-saved-key]') === null);
    overview.local_ai.host = savedAiHost;
    alexEntry.policy.enabled = true;
    overview.local_ai.children[1].policy.enabled = true;
    await refresh();

    // Another copy of this Hub took over: Overview asks, and the button sends the PIN.
    overview.replaced_by = { device: "Maya's laptop", url: 'http://192.168.1.20:8480', since: 1796256000 };
    await cdp.eval(`window.location.hash = '#overview'; document.getElementById('refreshBtn').click()`);
    await cdp.waitFor(() => document.querySelector('.replaced') !== null);
    assert.match(await cdp.eval(`document.querySelector('.replaced').innerText`), /Is this your Hub now\?\s+Maya's laptop follows another copy of it at 192\.168\.1\.20:8480/);
    await cdp.eval(`document.querySelector('.replaced input').value = '482915'; Array.from(document.querySelectorAll('.replaced button')).find((b) => b.textContent === 'Use This Hub').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('This is your Hub'));
    assert.deepEqual(sent.filter(([p]) => p.endsWith('/api/hub/use')), [['POST /api/hub/use', { pin: '482915' }]]);
    // Without a Parent PIN there is nothing to type: the owner's Tailscale sign-in decides.
    overview.setup.pin_configured = false;
    await refresh();
    await cdp.waitFor(() => document.querySelector('.replaced') !== null && document.querySelector('.replaced input') === null);
    assert.match(await cdp.eval(`document.querySelector('.replaced').innerText`), /no Parent PIN, so only .+ can choose it/);
    overview.setup.pin_configured = true;
    delete overview.replaced_by;
    // The other copy didn't answer: the warning stays until it stopped or a parent says it is off.
    overview.other_copy_on = 'new-server';
    await refresh();
    await cdp.waitFor(() => document.querySelector('.replaced') === null && document.querySelector('.other-copy-on') !== null);
    assert.match(await cdp.eval(`document.querySelector('.other-copy-on').innerText`), /new-server hasn't stopped yet[\s\S]*both can change rules/);
    await cdp.eval(`document.querySelector('.other-copy-on button').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('Vesper stops it'));
    assert.ok(sent.some(([p]) => p === 'POST /api/hub/other-is-off'));
    delete overview.other_copy_on;
    await refresh();
    await cdp.waitFor(() => document.querySelector('.other-copy-on') === null);

    // A new computer asks to become the Hub: Move sends the PIN, and the card names what won't follow by itself.
    overview.moves = [{ request_id: 'mv-1', computer: 'new-server', address: '192.168.1.60', code: '735102' }];
    await refresh();
    await cdp.waitFor(() => document.querySelector('.hub-move') !== null);
    assert.match(await cdp.eval(`document.querySelector('.hub-move').innerText`), /new-server wants to become your Hub[\s\S]*735 102[\s\S]*First update maya-desktop[\s\S]*leo-tablet can't follow by itself/);
    await cdp.eval(`document.querySelector('.hub-move input').value = '482915'; Array.from(document.querySelectorAll('.hub-move button')).find((b) => b.textContent === 'Move').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('Moving to new-server'));
    assert.deepEqual(sent.filter(([p]) => p.includes('/api/moves/')), [['POST /api/moves/mv-1', { approve: true, pin: '482915' }]]);
    // Afterwards the old Hub points to the new one, and the new one names the devices still to follow.
    overview.moves = [];
    overview.moved = { computer: 'new-server', lan_url: 'http://192.168.1.60:8480', tailscale_url: '', pinned: true, children_here: ['Alex', 'Leo'] };
    await refresh();
    await cdp.waitFor(() => document.querySelector('.hub-moved') !== null);
    assert.equal(await cdp.eval(`document.querySelector('.hub-moved a').getAttribute('href')`), 'http://192.168.1.60:8480');
    assert.match(await cdp.eval(`document.querySelector('.hub-moved').textContent`), /Alex and Leo have an account here, with no limits from when you erase it[\s\S]*remove --sync-role hub[\s\S]*wipe the whole disk/);
    // When the old computer can't be erased safely, the reason stays on the page.
    await cdp.eval(`document.querySelectorAll('.hub-moved input')[1].value = '482915'; Array.from(document.querySelectorAll('.hub-moved button')).find((b) => b.textContent === 'Erase This Old Hub').click()`);
    await cdp.waitFor(() => document.querySelector('.erase-problem')?.textContent.includes('sudo tailscale serve --https=8443 off'));
    assert.equal(await cdp.eval(`document.querySelector('.erase-problem').closest('details').open`), true);
    cdp.errors.splice(0, cdp.errors.length, ...cdp.errors.filter((e) => !e.includes('409')));
    delete overview.moved;
    const synced = overview.sync.devices.filter((d) => !d.last_seen);
    for (const d of synced) d.last_seen = new Date().toISOString();
    overview.moved_here = { from: 'http://192.168.1.40:8480', since: Math.floor(Date.now() / 1000) - 120 };
    await refresh();
    await cdp.waitFor(() => document.querySelector('.hub-following') !== null && document.querySelector('.hub-moved') === null);
    assert.match(await cdp.eval(`document.querySelector('.hub-following').innerText`), /Waiting for leo-tablet/);
    delete overview.moved_here;
    // After a restore, every device the backup allows is listed until a parent confirms.
    overview.restored_at = new Date().toISOString();
    await refresh();
    await cdp.waitFor(() => document.querySelector('.hub-restored') !== null && document.querySelector('.hub-following') === null);
    assert.match(await cdp.eval(`document.querySelector('.hub-restored').innerText`), /leo-tablet[\s\S]*Remove[\s\S]*These Are All Ours/);
    await cdp.eval(`document.querySelector('.hub-restored .list-row button').click()`);
    await cdp.waitFor(() => document.querySelector('.hub-restored').textContent.includes('Confirm Remove'));
    await cdp.eval(`Array.from(document.querySelectorAll('.hub-restored button')).find((b) => b.textContent === 'Cancel').click()`);
    await cdp.eval(`Array.from(document.querySelectorAll('.hub-restored button')).find((b) => b.textContent === 'These Are All Ours').click()`);
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('Vesper keeps these devices'));
    assert.ok(sent.some(([p]) => p === 'POST /api/hub/devices-checked'));
    delete overview.restored_at;
    for (const d of synced) delete d.last_seen;
    delete overview.moves;
    await refresh();
    await cdp.waitFor(() => document.querySelector('.hub-restored') === null);

    // A computer asking to sign in as a parent shows its code on Overview, and each button sends that decision.
    overview.sign_ins = [
      { request_id: 'si-1', computer: 'robin-desktop (robin)', address: '192.168.1.50', code: '048291' },
      { request_id: 'si-2', computer: 'old-laptop (robin)', address: '192.168.1.51', code: '771204' },
    ];
    await cdp.eval(`window.location.hash = '#overview'; document.getElementById('refreshBtn').click()`);
    await cdp.waitFor(() => document.querySelectorAll('.sign-in').length === 2);
    assert.match(await cdp.eval(`document.querySelector('.sign-in').innerText`), /robin-desktop \(robin\) wants to manage Vesper[\s\S]*048 291/);
    for (const [index, label] of [[0, 'Allow'], [1, 'Refuse']]) {
      await cdp.eval(`Array.from(document.querySelectorAll('.sign-in')[${index}].querySelectorAll('button')).find((b) => b.textContent === '${label}').click()`);
    }
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('Refused old-laptop'));
    assert.deepEqual(sent.filter(([p]) => p.includes('/sign-ins/')), [['POST /api/sign-ins/si-1', { approve: true }], ['POST /api/sign-ins/si-2', { approve: false }]]);
    delete overview.sign_ins;
    await refresh();
    await cdp.waitFor(() => document.querySelector('.sign-in') === null);

    // A computer that can't tell who is signed in gets a card, because time limits may not work there.
    const den = overview.sync.devices[0];
    den.sessions_unreadable = true;
    overview.setup.sessions_error = 'could not run loginctl';
    await refresh();
    await cdp.waitFor(() => document.querySelectorAll('.sign-ins-unread').length === 2);
    const unread = await cdp.eval(`Array.from(document.querySelectorAll('.sign-ins-unread')).map((c) => c.innerText)`);
    assert.match(unread[0], /can't tell who is signed in on the Hub computer/);
    assert.ok(unread[1].includes(`can't tell who is signed in on ${den.device_name}`));
    if (process.env.VESPER_SHOT_SIGN_INS) {
      const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
      fs.writeFileSync(process.env.VESPER_SHOT_SIGN_INS, Buffer.from(data, 'base64'));
    }
    delete den.sessions_unreadable;
    delete overview.setup.sessions_error;
    // A child who is an administrator on their own computer gets a card. An account that is no child's doesn't.
    den.admin_children = ['alex', 'robin'];
    await refresh();
    await cdp.waitFor(() => document.querySelector('.sign-ins-unread') === null && document.querySelector('.device-admin'));
    const deviceAdmins = await cdp.eval(`Array.from(document.querySelectorAll('.device-admin')).map((c) => c.innerText)`);
    assert.equal(deviceAdmins.length, 1);
    assert.match(deviceAdmins[0], /Alex can turn Vesper off on alex-laptop/);
    if (process.env.VESPER_SHOT_ADMINS) {
      await cdp.eval(`document.querySelector('.device-admin').scrollIntoView({ block: 'start' })`);
      const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
      fs.writeFileSync(process.env.VESPER_SHOT_ADMINS, Buffer.from(data, 'base64'));
    }
    delete den.admin_children;
    await refresh();
    await cdp.waitFor(() => document.querySelector('.device-admin') === null);

    // A child in the group input gets a card of its own, for the Hub and for each computer.
    den.input_children = ['maya', 'robin'];
    overview.children.find((k) => k.status.child.username === 'alex').hub_input_group = true;
    await refresh();
    await cdp.waitFor(() => document.querySelectorAll('.input-group').length === 2);
    const inputCards = await cdp.eval(`Array.from(document.querySelectorAll('.input-group')).map((c) => c.innerText)`);
    assert.match(inputCards[0], /Alex can read every key typed on the Hub computer[\s\S]*sudo gpasswd -d alex input[\s\S]*Then only the restart is missing/);
    assert.match(inputCards[1], /Maya can read every key typed on alex-laptop[\s\S]*sudo gpasswd -d maya input/);
    if (process.env.VESPER_SHOT_INPUT) {
      await cdp.eval(`document.querySelector('.input-group').scrollIntoView({ block: 'start' })`);
      const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
      fs.writeFileSync(process.env.VESPER_SHOT_INPUT, Buffer.from(data, 'base64'));
    }
    delete den.input_children;
    for (const k of overview.children) delete k.hub_input_group;
    await refresh();
    await cdp.waitFor(() => document.querySelector('.input-group') === null);

    // A child who can still become root on the Hub, or whose account couldn't be checked, gets a card. The others don't.
    const [first, second, third] = overview.children;
    first.hub_root_access = { result: 'found', ways: ['the group docker', 'the sudo rule (ALL) NOPASSWD: ALL'] };
    second.hub_root_access = { result: 'unknown', why: 'could not run sudo' };
    third.hub_root_access = { result: 'none' };
    await cdp.eval(`document.getElementById('refreshBtn').click()`);
    await cdp.waitFor(() => document.querySelectorAll('.root-access').length === 2);
    const warnings = await cdp.eval(`Array.from(document.querySelectorAll('.root-access')).map((c) => c.innerText)`);
    assert.match(warnings[0], new RegExp(`${first.status.child.display_name} can still become an administrator[\\s\\S]*the group docker[\\s\\S]*the sudo rule \\(ALL\\) NOPASSWD: ALL`));
    assert.match(warnings[1], new RegExp(`couldn't check whether ${second.status.child.display_name}[\\s\\S]*could not run sudo`));
    if (process.env.VESPER_SHOT) {
      await cdp.eval(`document.querySelector('.root-access').scrollIntoView({ block: 'start' })`);
      const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
      fs.writeFileSync(process.env.VESPER_SHOT, Buffer.from(data, 'base64'));
    }
    for (const c of [first, second, third]) delete c.hub_root_access;
    await refresh();
    await cdp.waitFor(() => document.querySelector('.root-access') === null);
    await cdp.eval(`window.location.hash = '#settings'`);
    await cdp.waitFor(() => document.querySelector('#sec-settings-access') !== null);

    // Expand 03 Access & Security -> create & revoke Parent Desktop token
    await cdp.eval(`(() => {
      if (!document.getElementById('sec-parent-tokens')) {
        document.querySelector('#sec-settings-access .collapse-head')?.click();
      }
    })()`);
    await cdp.waitFor(() => document.getElementById('sec-parent-tokens') !== null);
    await cdp.eval(`(() => {
      Array.from(document.querySelectorAll('#sec-parent-tokens button')).find((b) => b.textContent.startsWith('Use a Token')).click();
      const form = document.querySelector('#sec-parent-tokens form');
      const input = form.querySelector('input[type="text"]');
      input.value = 'Parent Laptop';
      form.requestSubmit();
    })()`);
    await cdp.waitFor(() => document.getElementById('sec-parent-tokens').textContent.includes('New Token: Parent Laptop'));
    assert.equal(overview.guardian_tokens.some((t) => t.label === 'Parent Laptop'), true, 'Creating Parent Desktop token must add it to overview');
    await cdp.eval(`(() => {
      const row = Array.from(document.querySelectorAll('#sec-parent-tokens .list-row')).find((r) => r.textContent.includes('Parent Laptop'));
      Array.from(row.querySelectorAll('button')).find((b) => b.textContent === 'Sign Out')?.click();
    })()`);
    await cdp.waitFor(() => !Array.from(document.querySelectorAll('#sec-parent-tokens .list-row')).some((r) => r.textContent.includes('Parent Laptop')));
    assert.equal(overview.guardian_tokens.some((t) => t.label === 'Parent Laptop'), false, 'Revoking Parent Desktop token must remove it');

    // The phone tip opens and closes from the Tailscale Serve row.
    const clickAccess = (label) => cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-access button')).find((b) => b.textContent === '${label}').click()`);
    await clickAccess('Install on Phone');
    await cdp.waitFor(() => /hub\.family\.ts\.net:8443 in Safari\/Chrome .* Add to Home Screen/.test(document.getElementById('sec-settings-access').textContent));
    await clickAccess('Hide Phone Tip');
    await cdp.waitFor(() => !document.getElementById('sec-settings-access').textContent.includes('Add to Home Screen'));

    // Expand 07 Advanced -> set and clear Spoke Hub migration redirect
    await cdp.eval(`(() => {
      if (!document.getElementById('sec-hub-migration')) {
        document.querySelector('#sec-settings-advanced .collapse-head')?.click();
      }
    })()`);
    await cdp.waitFor(() => document.getElementById('sec-hub-migration') !== null);
    await cdp.eval(`(() => {
      const form = document.querySelector('#sec-hub-migration form');
      const input = form.querySelector('input[type="url"]');
      input.value = 'https://new-hub.family.ts.net:8443';
      form.requestSubmit();
    })()`);
    await cdp.waitFor(() => document.getElementById('sec-hub-migration').textContent.includes('Redirect Active'));
    assert.equal(overview.sync.redirect_hub_url, 'https://new-hub.family.ts.net:8443', 'Redirect Spokes form must set redirect_hub_url');
    await cdp.eval(`Array.from(document.querySelectorAll('#sec-hub-migration button')).find((b) => b.textContent === 'Clear Redirect')?.click()`);
    await cdp.waitFor(() => !document.getElementById('sec-hub-migration').textContent.includes('Redirect Active'));
    assert.equal(overview.sync.redirect_hub_url, null, 'Clear Redirect must clear redirect_hub_url');

    // 5. Light mode & 390px narrow layout zero-overflow checks (Overview + Activity All & Single Kid + Setup)
    await fetch(`${baseUrl}/mock/theme?mode=light`);
    await refresh();
    await cdp.waitFor(() => document.documentElement.getAttribute('data-theme-mode') === 'light');
    await cdp.setViewport(390, 844);
    const mobileSetupOverflow = await cdp.eval(`document.documentElement.scrollWidth - document.documentElement.clientWidth`);
    assert.equal(mobileSetupOverflow, 0, '390px narrow Setup tab with Parent Tokens & Hub Migration must have zero horizontal overflow');
    await cdp.eval(`document.querySelector('[data-tab="overview"]').click()`);
    const mobileOverflow = await cdp.eval(`document.documentElement.scrollWidth - document.documentElement.clientWidth`);
    assert.equal(mobileOverflow, 0, '390px narrow Overview must have zero horizontal overflow');
    await cdp.eval(`document.querySelector('[data-tab="requests"]').click()`);
    await cdp.waitFor(() => document.getElementById('sec-requests-cooldowns') !== null);
    const mobileRequestsOverflow = await cdp.eval(`document.documentElement.scrollWidth - document.documentElement.clientWidth`);
    assert.equal(mobileRequestsOverflow, 0, '390px narrow Requests tab with cooldowns must have zero horizontal overflow');
    await cdp.eval(`document.querySelector('[data-tab="activity"]').click()`);
    await cdp.waitFor(() => document.querySelector('#tab-activity .kid-breakdown') !== null);
    const mobileActivityOverflow = await cdp.eval(`document.documentElement.scrollWidth - document.documentElement.clientWidth`);
    assert.equal(mobileActivityOverflow, 0, '390px narrow All-kids Activity must have zero horizontal overflow');
    await cdp.eval(`document.querySelector('#tab-activity .kid-tabs button[data-kid="alex"]')?.click()`);
    await cdp.waitFor(() => document.querySelector('#tab-activity .bar-budget-line') !== null);
    const mobileKidActivityOverflow = await cdp.eval(`document.documentElement.scrollWidth - document.documentElement.clientWidth`);
    assert.equal(mobileKidActivityOverflow, 0, '390px narrow single-kid Activity must have zero horizontal overflow');

    // Live updates come back after the Hub restarts behind a proxy that answers with an error first.
    live.status = 502;
    for (const stream of live.streams) stream.end();
    live.streams.clear();
    await cdp.waitFor(() => document.getElementById('sseLabel').textContent === 'Reconnecting');
    await cdp.waitFor(() => document.getElementById('sseLabel').textContent === 'Live', 12000);
    cdp.errors = cdp.errors.filter((e) => !e.includes('502'));

    // 6. A console opened from a parent PC (?pc=) offers to update that PC only when it is behind.
    const pcCardText = async (pc) => {
      await cdp.send('Page.navigate', { url: `${baseUrl}/?pc=${pc}` });
      await cdp.waitFor(() => document.querySelectorAll('#tab-overview .grid .card').length === 5);
      return cdp.eval(`Array.from(document.querySelectorAll('#tab-overview .card')).find((c) => c.textContent.startsWith('This PC'))?.textContent || ''`);
    };
    assert.equal(await pcCardText('0.11.1'), '', 'A parent PC on the latest version must not be offered an update');
    assert.equal(await pcCardText('%3Cimg%20src=x%3E'), '', 'An invalid ?pc= must be ignored');
    assert.match(await pcCardText('0.10.9'), /v0\.11\.1 available.*v0\.10\.9.*only Vesper/, 'A parent PC that is behind must be offered an app-only update');
    const pcOverflow = await cdp.eval(`document.documentElement.scrollWidth - document.documentElement.clientWidth`);
    assert.equal(pcOverflow, 0, '390px This PC card must have zero horizontal overflow');
    await cdp.eval(`Array.from(document.querySelectorAll('#tab-overview button')).find((b) => b.textContent === 'Update This PC').click()`);
    await cdp.waitFor(() => document.getElementById('tab-overview').textContent.includes('Vesper update started'));
    assert.equal(await cdp.eval('window.location.search'), '', 'Starting the update must drop the old version from the address');
    cdp.errors = cdp.errors.filter((e) => !e.includes('vesper://update')); // No handler in the test browser.

    // 7. Signing in, and what each rule form and confirmation sends to the Hub.
    // The place is a selector, or a selector and the text that tells one row or card from the others.
    const click = (place, label) => {
      const [selector, text = ''] = [place].flat();
      return cdp.eval(`(() => {
        const b = Array.from(document.querySelectorAll(${JSON.stringify(selector)})).filter((n) => n.textContent.includes(${JSON.stringify(text)}))
          .flatMap((n) => Array.from(n.querySelectorAll('button'))).find((x) => x.textContent === ${JSON.stringify(label)});
        if (!b) throw new Error(${JSON.stringify(`No "${label}" button in ${place}`)});
        b.click();
      })()`);
    };
    // Sets fields by the start of their label; an array fills a from/to pair.
    const fill = (scope, values) => cdp.eval(`(() => {
      for (const [label, value] of Object.entries(${JSON.stringify(values)})) {
        const field = Array.from(document.querySelectorAll('${scope} .field')).find((f) => f.textContent.startsWith(label));
        if (!field) throw new Error('No field ' + label);
        [value].flat().forEach((v, i) => {
          const input = field.querySelectorAll('input, select')[i];
          input.value = v;
          if (input.value !== v) throw new Error(label + ' does not accept ' + v);
          for (const type of ['input', 'change']) input.dispatchEvent(new Event(type, { bubbles: true }));
        });
      }
    })()`);
    // Clicks, waits until the page is done, and returns the writes that reached the Hub.
    const submit = async (place, label) => {
      await idle();
      sent.length = 0;
      await click(place, label);
      await idle();
      return [...sent];
    };
    const signIn = () => cdp.eval(`document.getElementById('authPinInput').value = '1234'; document.getElementById('authForm').requestSubmit()`);
    const gateShown = () => !document.getElementById('authGate').classList.contains('hidden');

    // A link opened before sign-in keeps its child, and the app list still loads.
    const pausedUntil = (mins) => new Date(Date.now() + mins * 60000).toISOString();
    const monWedFriMask = 0b0010101;
    mayaSaved.focus_windows = [{ id: 'fw9', label: 'Piano', day_mask: monWedFriMask, window: { start: '16:00:00', end: '17:00:00' }, pause_budget: false }];
    mayaSaved.app_rules = [{ id: 'ar9', label: 'Krita', match_type: 'flatpak', match_value: 'org.kde.krita', action: 'limit', daily_limit_mins: 30, allowed_day_mask: monWedFriMask, allowed_window: { start: '15:00:00', end: '18:00:00' } }];
    mayaSaved.web_rules = [
      { id: 'wr9', domain: 'timed.example', action: 'pause', paused_until: pausedUntil(9.5) },
      { id: 'wr10', domain: 'expired.example', action: 'pause', paused_until: pausedUntil(-5) },
      { id: 'wr11', domain: 'open.example', action: 'pause', paused_until: null },
    ];
    overview.auth_mode = 'cookie';
    live.signedOut = true;
    await cdp.setViewport(1280, 900);
    await cdp.send('Page.navigate', { url: 'about:blank' });
    await cdp.send('Page.navigate', { url: `${baseUrl}/#rules/maya/apps` });
    await cdp.waitFor(() => document.getElementById('authGate')?.classList.contains('hidden') === false);
    await signIn();
    await cdp.waitFor(() => document.getElementById('sec-rules-apps') !== null);
    assert.match(await cdp.eval(`document.querySelector('#tab-rules .kid-tabs .selected').textContent`), /Maya/, 'A rules link opened before sign-in must keep its child');
    for (let i = 0; i < 100 && !/Krita.*App on maya-desktop/.test(await searchLimits('krita')); i++) await new Promise((r) => setTimeout(r, 30));
    assert.match(await searchLimits('krita'), /App on maya-desktop · Now: 30m a day, Mon, Wed, Fri, 15:00–18:00/);
    await searchLimits('');
    cdp.errors = cdp.errors.filter((e) => !e.includes('401'));

    // Copying rules sends a timed pause's remaining minutes, an open-ended pause without an end, and no expired pause.
    await click('#tab-rules', 'Copy Rules to Siblings…');
    const zoeRules = (await submit('#tab-rules', 'Copy Selected Rules')).filter(([path]) => path === 'POST /api/kids/zoe/web-rules').map(([, body]) => body);
    assert.deepEqual(zoeRules, [{ domain: 'timed.example', action: 'pause', pause_mins: 10 }, { domain: 'open.example', action: 'pause' }]);

    // Editing keeps days the menu does not list.
    const focus = { label: 'Piano', day_mask: monWedFriMask, window: '16:00-17:00', pause_budget: false };
    await click('#sec-rules-focus', 'Edit');
    assert.deepEqual(await submit('#sec-rules-focus', 'Save Changes'), [['POST /api/kids/maya/focus-windows', focus], ['DELETE /api/focus-windows/fw9', {}]]);
    await click('#sec-rules-focus', '+ Add Window');
    await fill('#sec-rules-focus form', { 'Window label': 'Reading', Days: '96', 'Focus hours': ['09:00', '10:15'] });
    assert.deepEqual(await submit('#sec-rules-focus', 'Add Focus Window'), [['POST /api/kids/maya/focus-windows', { label: 'Reading', day_mask: 96, window: '09:00-10:15', pause_budget: true }]]);

    const krita = { label: 'Krita', match_type: 'flatpak', match_value: 'org.kde.krita', action: 'limit', daily_limit_mins: 45, allowed_day_mask: monWedFriMask, allowed_window: '15:00-18:00' };
    await click('#sec-rules-apps', 'Change');
    await fill('#sec-rules-apps form', { 'Daily limit': '45' });
    assert.deepEqual(await submit('#sec-rules-apps', 'Save'), [['POST /api/kids/maya/apps', krita], ['DELETE /api/apps/ar9', {}]]);
    await click('#sec-rules-apps', 'Use an exact app ID');
    await fill('#sec-rules-apps form', { Name: 'Firefox', 'Kind of ID': 'binary', 'Exact ID': 'firefox' });
    assert.deepEqual(await submit('#sec-rules-apps', 'Choose a Limit'), []);
    assert.deepEqual(await submit('#sec-rules-apps', '1h'), [['POST /api/kids/maya/apps', { label: 'Firefox', match_type: 'binary', match_value: 'firefox', action: 'limit', daily_limit_mins: 60, allowed_day_mask: null, allowed_window: null }]]);

    // Saving the Change form untouched keeps a block, for one child and when only one of all the kids is blocked.
    mayaSaved.app_rules = [{ id: 'ar8', label: 'Krita', match_type: 'flatpak', match_value: 'org.kde.krita', action: 'block' }];
    mayaSaved.web_rules = [];
    const changeKrita = () => cdp.eval(`Array.from(document.querySelectorAll('#sec-rules-apps .limit-row')).find((row) => row.querySelector('.row-title').textContent === 'Krita').querySelector('[aria-expanded]').click()`);
    const blockedForMaya = structuredClone(mayaSaved.app_rules);
    await refresh();
    await changeKrita();
    assert.deepEqual(await submit('#sec-rules-apps', 'Save'), []);
    await click('#tab-rules .kid-tabs', 'All kids');
    for (const first of [[], [{ ...blockedForMaya[0], id: 'ar7', action: 'limit', daily_limit_mins: 60 }]]) {
      overview.children[0].app_rules = first;
      await refresh();
      await changeKrita();
      assert.deepEqual(await submit('#sec-rules-apps', 'Save'), []);
    }
    assert.deepEqual(mayaSaved.app_rules, blockedForMaya);
    await changeKrita();
    await fill('#sec-rules-apps form', { 'Daily limit': '20' });
    await submit('#sec-rules-apps', 'Save');
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('Krita: 20m a day for all kids'));
    assert.deepEqual(overview.children.map((k) => k.app_rules.filter((r) => r.label === 'Krita').map((r) => [r.action, r.daily_limit_mins])), overview.children.map(() => [['limit', 20]]));
    await cdp.eval(`Array.from(document.querySelectorAll('#tab-rules .kid-tabs button')).find((b) => b.textContent.includes('Maya')).click()`);

    mayaSaved.app_rules = [];
    await refresh();
    await searchLimits('site.example');
    assert.deepEqual(await submit('#sec-rules-apps', '30m'), [['POST /api/kids/maya/web-rules', { domain: 'site.example', action: 'limit', daily_limit_mins: 30 }]]);
    await cdp.waitFor(() => document.getElementById('toast').textContent.includes('site.example'));
    await click('#sec-rules-apps', 'Change');
    await fill('#sec-rules-apps form', { 'Daily limit': '25' });
    assert.deepEqual(await submit('#sec-rules-apps', 'Save'), [['POST /api/kids/maya/web-rules', { domain: 'site.example', action: 'limit', daily_limit_mins: 25 }]]);
    await click('#sec-rules-apps', 'Change');
    assert.deepEqual(await submit('#sec-rules-apps', 'Pause 24h'), [['POST /api/kids/maya/web-rules', { domain: 'site.example', action: 'pause', pause_mins: 1440 }]]);
    assert.match((await submit('#sec-rules-apps', 'Remove')).join(), /^DELETE \/api\/web-rules\/wr\d+,/);

    const filter = {
      enabled: true, dns_server: '9.9.9.9', dns_hostname: 'dns.quad9.net', block_doh_dot: true, apply_browser_policies: false,
      force_safe_search: true, disable_incognito: true, disable_devtools: false, blocked_domains: [], allowed_domains: [],
    };
    const pickDns = (name) => cdp.eval(`Array.from(document.querySelectorAll('.provider-btn')).find((b) => b.textContent.startsWith('${name}')).click()`);
    await pickDns('Quad9');
    assert.deepEqual(await submit('#sec-rules-web', 'Save Web & DNS Settings'), [['PUT /api/kids/maya/web-filter', filter]]);
    await pickDns('Router');
    await cdp.eval(`Array.from(document.querySelectorAll('#sec-rules-web .check-row')).find((r) => r.textContent.startsWith('Block encrypted DNS')).click()`);
    assert.deepEqual(await submit('#sec-rules-web', 'Save Web & DNS Settings'), [['PUT /api/kids/maya/web-filter', { ...filter, enabled: false, dns_server: null, dns_hostname: null, block_doh_dot: false }]]);

    // Two-step confirmations: the first click sends nothing, Cancel goes back, the second click acts.
    await cdp.eval(`window.location.hash = '#settings/maint'`);
    await cdp.waitFor(() => document.querySelector('#sec-settings-maint .divider') !== null);
    await submit('#sec-settings-computers', '+ Add Computer');
    const computers = await cdp.eval(`document.querySelector('#sec-settings-computers').textContent`);
    assert.match(computers, /1 older device still uses the shared household key: leo-tablet \(v0\.11\.1, last seen /);
    assert.match(computers, /Waiting for your OK: Maya\./);
    assert.match(computers, /Refused at .*another computer at 192\.168\.1\.44 \(accounts: maya\) also syncs as this one.*pair it again with a code\./);
    assert.deepEqual(await submit('#sec-settings-computers', 'Allow Maya here'), [['POST /api/sync/devices/alex-laptop/children', { username: 'maya' }]]);
    assert.match(computers, /Rotating the sync token cuts off only devices that still use it\..*use Remove next to a lost one\./);
    const enrolled = await submit('#sec-settings-computers', '+ Enroll Robin');
    assert.deepEqual(enrolled.slice(0, 2), [['POST /api/kids', { username: 'robin', display_name: 'Robin' }], ['POST /api/sync/devices/alex-laptop/children', { username: 'robin' }]], 'enrolling on a computer also allows the child there');
    await submit('#sec-settings-computers', 'Manual 1-Line Command (Advanced)');
    await fill('#sec-settings-computers form', { "Kid's machine name": 'study-pc', 'Child Linux username': 'alex, sam' });
    assert.deepEqual(await submit('#sec-settings-computers', 'Generate Manual Spoke Command'), [['POST /api/sync/pairing', { device_name: 'study-pc', kids: ['alex', 'sam'] }]]);
    await fill('#sec-settings-computers form.divider', { 'Tablet name': 'maya-tablet', 'Child Linux username': 'maya' });
    assert.deepEqual(await submit('#sec-settings-computers', 'Make Tablet Pairing Text'), [['POST /api/sync/pairing', { device_name: 'maya-tablet', kids: ['maya'] }]]);
    const tablet = await cdp.eval(`document.querySelector('#sec-settings-computers').textContent`);
    const pairingText = JSON.parse(tablet.match(/\{"vesper_pair".*?\}/)[0]);
    assert.deepEqual(pairingText, { vesper_pair: true, hub_url: 'https://hub.family.ts.net:8443', sync_token: pairingText.sync_token, device_name: 'maya-tablet', child_username: 'maya' });
    assert.match(pairingText.sync_token, /^vsk_mock_setup_key_/);
    assert.match(tablet, /adb shell dpm set-device-owner dev\.deusvult\.vesper\/\.dpc\.VesperAdminReceiver/);
    await submit('#sec-settings-computers', 'Hide Manual 1-Line Command');
    // Home Wi-Fi that a laptop can't use yet comes with the button that fixes it.
    const wifi = overview.setup.web_access, turnOn = ['POST /api/setup/lan', { enabled: true, port: 8480 }];
    for (const [changes, text, label, request] of [
      [{ lan_enabled: false }, 'For one that only uses home Wi-Fi', 'Turn On Home Wi-Fi', turnOn],
      [{ lan_enabled: true, lan_problem: 'firewall' }, 'firewall keeps phones and laptops', 'Let Home Wi-Fi In', turnOn],
      [{ lan_problem: 'port_in_use' }, 'Another program on this computer uses port 8480', 'Change the Port'],
    ]) {
      Object.assign(wifi, changes);
      await refresh();
      await cdp.waitFor(`() => document.querySelector('#sec-settings-computers .home-wifi')?.textContent.includes(${JSON.stringify(text)})`);
      if (request) assert.deepEqual(await submit('#sec-settings-computers', label), [request]);
      else await cdp.eval(`if (!Array.from(document.querySelectorAll('.home-wifi button')).some((b) => b.textContent === '${label}')) throw new Error('no button')`);
    }
    delete wifi.lan_problem;
    await refresh();
    await cdp.waitFor(() => !document.querySelector('.home-wifi'));
    for (const [scope, label, confirm, request] of [
      ['#sec-settings-computers', 'Remove', 'Confirm Remove', ['DELETE /api/sync/devices/alex-laptop', {}]],
      ['#sec-settings-computers', 'Rotate Sync Token', 'Confirm Rotate Token', ['POST /api/sync/rotate-token', {}]],
      ['#sec-settings-accounts', 'Remove', 'Confirm Remove', ['DELETE /api/kids/alex', {}]],
      ['#sec-settings-maint', 'Reboot', 'Confirm Reboot', ['POST /api/maint/jobs', { device_id: 'alex-laptop', action: 'reboot' }]],
    ]) {
      assert.deepEqual(await submit(scope, label), [], `${label} must ask first`);
      assert.deepEqual(await submit(scope, 'Cancel'), []);
      await submit(scope, label);
      assert.deepEqual(await submit(scope, confirm), [request]);
    }

    // Remote Screen Assist offers a view only for the computer a child is using, if it can share its screen.
    await cdp.eval(`window.location.hash = '#settings/gliff'`);
    await cdp.waitFor(() => document.getElementById('sec-settings-gliff')?.textContent.includes('Alex'));
    const assist = await cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-gliff .list-row')).slice(0, 3).map((r) => [r.textContent, Array.from(r.querySelectorAll('button')).map((b) => b.textContent).filter((t) => t.startsWith('View'))])`);
    assert.deepEqual(assist[0][1], ['View Screen']);
    assert.ok(assist[1][0].includes('SSH is off') && assist[1][1].length === 0, 'a computer that lacks something says what, and offers no view');
    assert.ok(assist[2][0].includes("Tablets can't share their screen") && !assist[2][0].includes('Enable'));
    await cdp.eval(`window.location.hash = '#overview'`);
    await cdp.waitFor(() => document.querySelectorAll('#tab-overview .grid .card').length === 5);
    const assistOn = async (kid) => cdp.eval(`(async () => {
      const card = () => Array.from(document.querySelectorAll('#tab-overview .grid .card')).find((c) => c.querySelector('.kid-name')?.textContent === '${kid}');
      const more = () => Array.from(card().querySelectorAll('button')).find((b) => b.textContent.startsWith('More'));
      if (!Array.from(card().querySelectorAll('button')).some((b) => b.textContent.startsWith('No School'))) more().click();
      await new Promise((r) => setTimeout(r, 50));
      return Array.from(card().querySelectorAll('button')).find((b) => /View Screen|Screen Assist/.test(b.textContent))?.textContent || null;
    })()`);
    assert.deepEqual([await assistOn('Alex'), await assistOn('Maya'), await assistOn('Leo')], ['View Screen', 'Set Up Screen Assist', null]);
    // Any page could open the link, so it names only the child. The browser refuses it here, without a real click.
    const viewLink = async (scope) => {
      cdp.links.length = 0;
      await click(scope, 'View Screen');
      for (let i = 0; i < 100 && cdp.links.length === 0; i++) await new Promise((r) => setTimeout(r, 30));
      return [...cdp.links];
    };
    await assistOn('Alex');
    assert.deepEqual(await viewLink('#tab-overview'), ['vesper://view/alex']);
    await cdp.eval(`window.location.hash = '#settings/gliff'`);
    await cdp.waitFor(() => document.getElementById('sec-settings-gliff')?.textContent.includes('Alex'));
    assert.deepEqual(await viewLink('#sec-settings-gliff'), ['vesper://view/alex']);
    await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true });
    await cdp.eval(`document.getElementById('refreshBtn').click()`);
    await cdp.waitFor(() => document.getElementById('sec-settings-gliff')?.textContent.includes("Phones and tablets can't view"));
    assert.ok(!await cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-gliff button')).some((b) => b.textContent.startsWith('View'))`), 'a phone has no Gliff to view with');
    await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: false });
    cdp.errors = cdp.errors.filter((e) => !e.includes("launch 'vesper:"));

    // Sign Out closes the live stream, and signing in opens one again.
    await cdp.eval(`window.location.hash = '#settings/access'`);
    await cdp.waitFor(() => document.querySelector('#sec-settings-access .divider') !== null);
    assert.equal(live.streams.size, 1);
    await click('#sec-settings-access', 'Sign Out');
    await cdp.waitFor(gateShown);
    for (let i = 0; i < 30 && live.streams.size > 0; i++) await new Promise((r) => setTimeout(r, 30));
    assert.equal(live.streams.size, 0, 'Sign Out must close the live event stream');
    await signIn();
    await cdp.waitFor(() => document.getElementById('sseLabel').textContent === 'Live');
    assert.equal(live.streams.size, 1, 'Signing in again must reopen the live event stream');

    // 8. Everyday buttons: the exact request each one sends.
    const sends = async (place, label, ...requests) => assert.deepEqual(await submit(place, label), requests, `"${label}" in ${place}`);
    const toastSays = (text) => cdp.waitFor(`() => document.getElementById('toast').textContent.includes(${JSON.stringify(text)})`);
    const type = (selector, value) => cdp.eval(`(() => {
      const input = document.querySelector(${JSON.stringify(selector)});
      input.value = ${JSON.stringify(value)};
      for (const type of ['input', 'change']) input.dispatchEvent(new Event(type, { bubbles: true }));
    })()`);
    const open = async (route, id) => {
      await cdp.eval(`window.location.hash = '#${route}'`);
      await cdp.waitFor(`() => document.querySelector('.tab-panel.active ${id}')`);
      await idle();
    };

    const card = (username) => ['#tab-overview .grid .card', `@${username}`];
    const zoe = overview.children.find((k) => k.status.child.username === 'zoe').status;
    const leo = overview.children.find((k) => k.status.child.username === 'leo').status;
    Object.assign(zoe, { time_bank_mins: 30, focus_mode: { active: false } });
    await open('overview', '.grid .card');
    const grant = (kid, minutes, kind, reason = 'Granted from Parent PWA') => [`POST /api/kids/${kid}/grant`, { minutes, kind, reason }];
    await sends(card('alex'), 'End Focus', ['POST /api/kids/alex/focus', { minutes: null, pause_budget: false }]);
    await sends(card('zoe'), '+15m', grant('zoe', 15, 'screen_time'));
    await sends(card('zoe'), '+1h', grant('zoe', 60, 'screen_time'));
    await sends(card('zoe'), 'Lock', ['POST /api/kids/zoe/lock', {}]);
    await sends(card('zoe'), 'Focus');
    await sends(card('zoe'), '45m', ['POST /api/kids/zoe/focus', { minutes: 45, pause_budget: true, reason: 'Homework' }]);
    await sends(card('zoe'), 'Focus');
    await cdp.eval(`document.querySelector('#tab-overview .sub-box .check-row').click()`);
    await sends(card('zoe'), '2h', ['POST /api/kids/zoe/focus', { minutes: 120, pause_budget: false, reason: 'Homework' }]);
    await sends(card('zoe'), 'More ▾');
    await sends(card('zoe'), 'Chores +30m', grant('zoe', 30, 'screen_time', 'Chores'));
    await sends(card('zoe'), 'No School', ['POST /api/kids/zoe/holiday', { enabled: true }]);
    await sends(card('zoe'), 'Bank (30m)…');
    await type('#tab-overview input[placeholder^="Reason"]', 'Lawn');
    await sends(card('zoe'), 'Award +1h', ['POST /api/kids/zoe/bank/adjust', { delta_mins: 60, reason: 'Lawn' }]);
    await sends(card('zoe'), '-15m', ['POST /api/kids/zoe/bank/adjust', { delta_mins: -15, reason: null }]);
    await sends(card('zoe'), 'Redeem 15m Now', ['POST /api/kids/zoe/bank/redeem', { minutes: 15 }]);

    // Everyone at once. A locked child turns Pause All and Lock into their opposites.
    await sends('#tab-overview .section-head', 'No School Today', ['POST /api/family/holiday', { enabled: true }]);
    await sends('#tab-overview .section-head', 'Dinner (1h)', ['POST /api/family/pause', { minutes: 60, reason: 'Dinner' }]);
    await sends('#tab-overview .section-head', 'Pause All', ['POST /api/family/pause', { minutes: null, reason: 'Family Time' }]);
    leo.access.lock_reason = 'manual_lock';
    zoe.holiday_today = true;
    await refresh();
    await sends('#tab-overview .section-head', 'Resume All', ['POST /api/family/resume', {}]);
    await sends(card('leo'), 'Unlock', ['POST /api/kids/leo/unlock', {}]);
    // "Locked" only once a computer has said so. Dinner and Pause All use the same card.
    const pc = (device_name, more) => ({ device_name, online: true, done: false, reports: true, ...more });
    const leoCard = () => cdp.eval(`Array.from(document.querySelectorAll('#tab-overview .grid .card')).find((c) => c.innerText.includes('@leo')).querySelector('.card-head').parentElement.innerText`);
    const shows = async (devices, pill, ...lines) => {
      leo.lock_devices = devices;
      await refresh();
      const text = await leoCard();
      assert.match(text, new RegExp(`^${pill}$`, 'mi'), text);
      for (const line of lines) assert.ok(text.includes(line), `${line}\n---\n${text}`);
    };
    await shows([pc('leo-pc')], 'Locking…', 'leo-pc is locking.');
    await shows([pc('leo-pc', { done: true })], 'Locked');
    await shows([pc('leo-pc', { online: false })], 'Lock Waiting', 'leo-pc is offline. It locks when it connects.');
    await shows([pc('leo-pc', { done: true }), pc('old-pc', { online: false })], 'Locked', 'old-pc is offline.');
    await shows([pc('leo-pc', { done: true }), pc('den-pc')], 'Locking…', 'den-pc is locking.');
    await shows([pc('leo-pc', { reports: false })], 'Lock Sent', "can't tell you when");
    leo.access.lock_reason = null;
    await shows([pc('leo-pc')], 'Unlocking…', 'leo-pc is unlocking.');
    leo.lock_devices = [];
    await refresh();
    await sends(card('zoe'), 'No School ✓', ['POST /api/kids/zoe/holiday', { enabled: false }]);

    // Requests: approve as asked, approve another amount, or deny.
    await open('requests', '.hotp');
    const asked = (text) => ['#tab-requests .hotp', text];
    await sends(asked('Maya asked for'), 'Approve +20m', ['POST /api/requests/req-1/resolve', { approve: true, override_mins: 20 }]);
    await toastSays('Approved +20m for Maya');
    await sends(asked('Maya asked for'), '+15m', ['POST /api/requests/req-1/resolve', { approve: true, override_mins: 15 }]);
    await sends(asked('Maya asked for'), 'Deny', ['POST /api/requests/req-1/resolve', { approve: false, override_mins: null }]);
    await toastSays('Denied request for Maya');
    await sends(asked('Sam asked to unlock'), '+1h', ['POST /api/requests/req-2/resolve', { approve: true, override_mins: 60 }]);
    await toastSays('Unlocked Stardew Valley (+60m) for Sam');

    // Activity: rules set from an app or website a child used.
    const alex = overview.children[0];
    alex.app_rules = [{ id: 'games', label: 'All Games', match_type: 'category', match_value: 'games', action: 'block' }];
    alex.web_rules = [];
    await refresh();
    await open('activity/alex/apps', '#sec-activity-apps');
    const stardew = (action, daily_limit_mins) => ['POST /api/kids/alex/apps', { label: 'Stardew Valley', match_type: 'steam_app_id', match_value: '413150', action, daily_limit_mins }];
    const app = ['#sec-activity-apps .activity-row', 'Stardew Valley'];
    await sends(app, 'Allow', stardew('allow', null));
    await sends(app, 'Block', stardew('block', null));
    const stardewId = alex.app_rules.find((r) => r.match_value === '413150').id;
    await sends(app, 'Remove Rule', [`DELETE /api/apps/${stardewId}`, {}]);
    const site = ['#sec-activity-web .activity-row', 'youtube.com'];
    const youtube = (action, extra) => ['POST /api/kids/alex/web-rules', { domain: 'youtube.com', action, ...extra }];
    await sends(site, 'Pause 1h', youtube('pause', { pause_mins: 60 }));
    await sends(site, 'Ban', youtube('block'));
    await sends(site, 'Unblock', [`DELETE /api/web-rules/${alex.web_rules[0].id}`, {}]);
    await sends(site, '30m/d', youtube('limit', { daily_limit_mins: 30 }));
    const found = async (text) => { await type('#sec-activity-web input', text); return cdp.eval(`document.querySelector('#sec-activity-web').textContent`); };
    assert.match(await found('redstone'), /youtube\.com/, 'the filter searches page titles');
    assert.match(await found('nosuchpage'), /No matching websites found/);
    await found('');

    // Claiming a new computer: ask it for a code, then send the code with the children to manage.
    const newPc = { device_id: 'pc-9', hostname: 'attic-pc', transport: 'lan', version: '0.11.1', distro: 'Arch', address: '192.168.1.70', code_ready: true, candidate_users: [{ username: 'max', display_name: 'Max' }, { username: 'eva', display_name: 'Eva', input_group: true }, { username: 'jo', display_name: 'Jo', admin: true }] };
    overview.sync.unclaimed = [newPc];
    await open('settings/computers', '#sec-settings-computers');
    await refresh();
    const pair = (name, body) => [`POST /api/pair/${name}`, { device_id: 'pc-9', ...body }];
    await sends('#sec-settings-computers', 'Claim', pair('challenge', { device_name: 'attic-pc', kids: ['max', 'eva'], kids_chosen: true, prefer_lan: true }));
    // An administrator is never ticked. Accept on that computer uses the ticks too, so each change goes to the Hub.
    const tick = async (name, kids) => {
      const from = sent.length;
      await cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-computers .check-row')).find((r) => r.textContent.includes('@${name}')).click()`);
      await idle();
      assert.deepEqual(sent.slice(from), [pair('challenge', { device_name: 'attic-pc', kids, kids_chosen: true, prefer_lan: true, keep_code: true })]);
    };
    // Without Omarchy, nothing on that computer's screen shows the code by itself.
    assert.match(await cdp.eval(`document.querySelector('#sec-settings-computers form.sub-box').innerText`), /from the terminal where you installed Vesper on attic-pc[\s\S]*vesperctl setup pair-code/);
    assert.match(await cdp.eval(`document.querySelector('.claim-admins').innerText`), /never ticks one for you[\s\S]*attic-pc/);
    assert.match(await cdp.eval(`Array.from(document.querySelectorAll('.claim-input')).map((c) => c.innerText).join()`), /^The account eva is in the group input on attic-pc.*gpasswd -d eva input[^,]*,[^,]*$/);
    if (process.env.VESPER_SHOT_CLAIM) {
      await cdp.eval(`document.querySelector('.claim-input').scrollIntoView({ block: 'end' })`);
      const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
      fs.writeFileSync(process.env.VESPER_SHOT_CLAIM, Buffer.from(data, 'base64'));
    }
    await tick('eva', ['max']);
    await tick('jo', ['max', 'jo']);
    // The ticks stay when the page is drawn again.
    await cdp.eval(`document.activeElement?.blur()`);
    await refresh();
    assert.deepEqual(await cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-computers form.sub-box .check-row input')).map((i) => i.checked)`), [true, false, true]);
    await tick('jo', ['max']);
    await tick('max', []);
    await sends('#sec-settings-computers', 'Re-send Code', pair('challenge', { device_name: 'attic-pc', kids: [], kids_chosen: true, prefer_lan: true }));
    await fill('#sec-settings-computers form.sub-box', { '6-digit Pair Code': '482-917' });
    await sends('#sec-settings-computers', 'Confirm & Pair');
    await toastSays("Tick your child's account first");
    await tick('max', ['max']);
    await fill('#sec-settings-computers form.sub-box', { '6-digit Pair Code': '' });
    await sends('#sec-settings-computers', 'Confirm & Pair');
    await toastSays('Enter the 6-digit code');
    await fill('#sec-settings-computers form.sub-box', { '6-digit Pair Code': '482-917', 'Friendly machine name': 'attic' });
    await sends('#sec-settings-computers', 'Confirm & Pair', pair('approve', { code: '482-917', device_name: 'attic', kids: ['max'], prefer_lan: true }));
    overview.sync.unclaimed = [];

    // Setup: the PIN, the owner, home Wi-Fi and Tailscale.
    await open('settings/access', '#sec-settings-access form');
    await fill('#sec-settings-access', { 'Current Parent PIN': '111111', 'New Parent PIN': '222222' });
    await sends('#sec-settings-access', 'Rotate PIN', ['POST /api/settings/pin', { pin: '222222', current_pin: '111111' }]);
    await fill('#sec-settings-access', { 'Primary Guardian Name': 'Jo' });
    await sends('#sec-settings-access', 'Update Owner', ['POST /api/setup/claim-owner', { display_name: 'Jo', enable_tailscale: false, https_port: 8443 }]);
    await refresh();
    await sends('#sec-settings-access', 'Disable LAN', ['POST /api/setup/lan', { enabled: false, port: 8480 }]);
    await refresh();
    await sends('#sec-settings-access', 'Update Port', ['POST /api/setup/tailscale', { https_port: 8443, disable: false }]);
    await refresh();
    await sends('#sec-settings-access', 'Disable', ['POST /api/setup/tailscale', { https_port: 8443, disable: true }]);
    await refresh();

    // Setup: updates and packages.
    overview.maint.jobs = [{ id: 'job-1', device_name: 'maya-desktop', action: 'system_update', status: 'failed', summary: 'Mirror timed out', log_tail: 'error: failed retrieving file' }];
    await open('settings/maint', '#sec-settings-maint form');
    await refresh();
    await sends('#sec-settings-maint', 'Check Release', ['POST /api/maint/check-release', {}]);
    await toastSays('Up to date (v0.11.1)');
    await cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-maint .check-row')).find((r) => r.textContent.startsWith('Only auto-update')).click()`);
    await sends('#sec-settings-maint', 'Save Auto-Update', ['POST /api/maint/auto-update', { enabled: true, only_when_idle: false, include_spokes: true }]);
    for (const [label, action] of [['Install', 'install_package'], ['Remove', 'remove_package']]) {
      await fill('#sec-settings-maint', { 'Target machine': 'maya-desktop', 'Package source': 'flatpak' });
      await type('#sec-settings-maint .inline-form input', 'org.kde.krita');
      await sends('#sec-settings-maint', label, ['POST /api/maint/jobs', { device_id: 'maya-desktop', action, source: 'flatpak', package_name: 'org.kde.krita' }]);
    }
    await sends('#sec-settings-maint', 'Log');
    assert.match(await cdp.eval(`document.querySelector('#sec-settings-maint').textContent`), /System & Omarchy Update · maya-desktopMirror timed outFailedHide Log.*error: failed retrieving file/);

    // Setup: parents' keys for viewing a screen.
    overview.remote.keys = [{ id: 'k7', label: 'Dad', public_key: 'ssh-ed25519 AAAA dad@laptop' }];
    await open('settings/gliff', '#sec-settings-gliff form');
    await refresh();
    await sends('#sec-settings-gliff', 'Remove', ['DELETE /api/remote/keys/k7', {}]);
    await fill('#sec-settings-gliff', { 'Guardian name': 'Mom', 'SSH public key': 'ssh-ed25519 BBBB mom@laptop' });
    await sends('#sec-settings-gliff', 'Add Guardian Key', ['POST /api/remote/keys', { label: 'Mom', public_key: 'ssh-ed25519 BBBB mom@laptop' }]);

    // Setup: alerts.
    overview.alert_phones = [{ id: 'ph-1', name: "Mom's phone", login: 'sam@example.com', added_at: new Date().toISOString() }];
    await open('settings/alerts', '#sec-settings-alerts form');
    await refresh();
    await sends('#sec-settings-alerts', 'Remove', ['DELETE /api/settings/notifications/phones/ph-1', {}]);
    await sends('#sec-settings-alerts', 'Send Test', ['POST /api/settings/notifications/test', {}]);
    await sends('#sec-settings-alerts', 'Send Weekly Summary', ['POST /api/settings/notifications/digest', {}]);
    await fill('#sec-settings-alerts', { 'Quiet hours': ['22:00', ''] });
    await sends('#sec-settings-alerts', 'Save Alerts');
    await toastSays('Set both quiet-hours start and end');
    await fill('#sec-settings-alerts', { 'Quiet hours': ['22:00', '06:30'], 'Request alert pacing': '15', 'ntfy or webhook': 'https://ntfy.example/new', 'Address that tapping': 'https://hub.example' });
    await cdp.eval(`Array.from(document.querySelectorAll('#sec-settings-alerts .check-row')).find((r) => r.textContent.startsWith('Notify on security')).click()`);
    await sends('#sec-settings-alerts', 'Save Alerts', ['PUT /api/settings/notifications', {
      webhook_url: 'https://ntfy.example/new', pwa_url: 'https://hub.example', on_requests: true, on_security_alerts: false, weekly_digest: true,
      quiet_start: '22:00', quiet_end: '06:30', min_request_interval_mins: 15,
    }]);

    // Setup: other parents, quick rewards and restoring a settings file.
    await open('settings/advanced', '#sec-settings-advanced form');
    await sends('#sec-settings-advanced', 'Remove', ['DELETE /api/setup/guardians/sam%40example.com', {}]);
    await type('#sec-settings-advanced input[type="email"]', 'pat@example.com');
    await sends('#sec-settings-advanced', '+ Add Co-Guardian', ['POST /api/setup/guardians', { login: 'pat@example.com' }]);
    await fill('#sec-settings-advanced', { 'Overview Quick-Grant': 'Dishes:20, Reading, Lawn: 45' });
    await sends('#sec-settings-advanced', 'Save Reward Presets', ['PUT /api/settings/rewards', { presets: [{ label: 'Dishes', minutes: 20 }, { label: 'Lawn', minutes: 45 }] }]);
    sent.length = 0;
    await cdp.eval(`(() => {
      const files = new DataTransfer(), input = document.querySelector('#sec-settings-advanced input[type="file"]');
      files.items.add(new File(['{"version":1}'], 'vesper-backup.json'));
      input.files = files.files;
      input.dispatchEvent(new Event('change'));
    })()`);
    await idle();
    await toastSays('Imported backup');
    assert.deepEqual(sent, [['POST /api/backup/import', { version: 1 }]]);

    // First setup: Overview lists the missing steps, and each one sends its own request.
    const ready = structuredClone(overview.setup);
    Object.assign(overview.setup, { owner: null, pin_configured: false });
    Object.assign(overview.setup.tailscale, { serve_active: false });
    Object.assign(overview.setup.web_access, { lan_enabled: false });
    await open('overview', '.grid .card');
    await refresh();
    await type('#tab-overview .setup-step input[placeholder^="Your name"]', 'Jordan');
    await sends('#tab-overview', 'Claim Ownership', ['POST /api/setup/claim-owner', { display_name: 'Jordan', enable_tailscale: true, https_port: 8443 }]);
    await refresh();
    await sends('#tab-overview', '1-Click Enable Tailscale Serve (:8443)', ['POST /api/setup/tailscale', { https_port: 8443, disable: false }]);
    await refresh();
    await type('#tab-overview .setup-step input[placeholder^="Choose a Parent PIN"]', '482915');
    await sends('#tab-overview', 'Save PIN', ['POST /api/settings/pin', { pin: '482915' }]);
    Object.assign(overview.setup, ready);
    await refresh();
    assert.equal(await cdp.eval(`document.querySelector('#tab-overview .setup-step')`), null, 'a Hub that is set up shows no setup steps');

    assert.deepEqual(cdp.errors, [], `Expected zero browser errors, got: ${cdp.errors.join('; ')}`);
    console.log('UI_SMOKE_OK: all 5 tabs, dark+light themes, 1280px+390px viewports, and interactive flows passed.');
  } finally {
    cleanup();
    server.close();
  }
}

main().catch((err) => {
  console.error('UI_SMOKE_FAILED:', err);
  process.exit(1);
});
