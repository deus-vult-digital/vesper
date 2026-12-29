// A tablet test: a real Hub on this machine and the app on a simulated Android tablet, used through its screen.
//
//   cargo build --manifest-path daemon/Cargo.toml && ./android/build-rust.sh --x86_64-only && tests/tablet/build.sh
//   tests/tablet/start.sh && node tests/tablet/tablet.mjs
//
// Needs `sudo`, Node 22+ and adb. Pictures go to tablet-results/.

import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const OUT = path.join(root, 'tablet-results');
const apk = (name) => path.join(root, `android/app/build/tablet/${name}.apk`);
const APP = 'dev.deusvult.vesper';
const PIN = '482915';
const LAN = Object.values(os.networkInterfaces()).flat().find((a) => a.family === 'IPv4' && !a.internal && /^(10|192\.168|172\.(1[6-9]|2\d|3[01]))\./.test(a.address)).address;
const HUB = `http://${LAN}:8480`;
process.env.PATH += `:${process.env.ANDROID_HOME}/platform-tools`;
fs.mkdirSync(OUT, { recursive: true });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, fn, timeoutMs = 60000) {
  const end = Date.now() + timeoutMs;
  let last;
  while (Date.now() < end) {
    try { last = await fn(); if (last) return last; } catch (e) { last = e; }
    await sleep(1000);
  }
  shot(`failed-${what.replace(/\W+/g, '-')}`);
  fs.writeFileSync(path.join(OUT, `${String(shots).padStart(2, '0')}-activities.txt`), sh('dumpsys activity activities'));
  assert.fail(`Timed out waiting for ${what}; last: ${last instanceof Error ? last.message : JSON.stringify(last)}; on screen: ${texts().join(' | ')}`);
}

// --- The tablet ---------------------------------------------------------------------------------

const adb = (...args) => execFileSync('adb', args, { encoding: 'utf8', timeout: 120000, maxBuffer: 1 << 26 });
const sh = (cmd) => spawnSync('adb', ['shell', cmd], { encoding: 'utf8', timeout: 60000, maxBuffer: 1 << 26 }).stdout ?? '';
let shots = 0;
function shot(name) { fs.writeFileSync(path.join(OUT, `${String(++shots).padStart(2, '0')}-${name}.png`), execFileSync('adb', ['exec-out', 'screencap', '-p'], { maxBuffer: 1 << 26 })); }
function nodes() {
  const xml = sh('uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 && cat /sdcard/ui.xml');
  const plain = (s) => s.replace(/&quot;/g, '"').replace(/&apos;/g, "'").replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&');
  return [...xml.matchAll(/<node (?:"[^"]*"|'[^']*'|[^"'>])*>/g)].map(([n]) => {
    const [x1, y1, x2, y2] = n.match(/bounds="\[(-?\d+),(-?\d+)\]\[(-?\d+),(-?\d+)\]"/).slice(1).map(Number);
    const text = n.match(/ text=(?:"([^"]*)"|'([^']*)')/); // single quotes around a text that has double ones
    return { text: plain(text[1] ?? text[2]), app: n.match(/ package="([^"]*)"/)[1], w: x2 - x1, h: y2 - y1, x: (x1 + x2) >> 1, y: (y1 + y2) >> 1 };
  });
}
const texts = () => nodes().map((n) => n.text).filter(Boolean);
const find = (what) => nodes().find((n) => (what instanceof RegExp ? what.test(n.text) : n.text === what));
const see = (what, ms) => until(`"${what}" on the screen`, () => find(what), ms);
async function tap(what) {
  const n = await until(`"${what}" to tap`, () => {
    const it = find(what);
    if (!it) sh('input swipe 600 1000 600 500 300');
    return it;
  });
  sh(`input tap ${n.x} ${n.y}`);
  await sleep(1000);
}
async function type(text) {
  // A slow tablet drops keys when many come at once, so this types a few and goes on from what has arrived.
  const arrived = () => Math.max(0, ...nodes().map((n) => n.text).filter((t) => text.startsWith(t) || t === '•'.repeat(t.length)).map((t) => t.length));
  for (let i = 0, have = 0; have < text.length; i++) {
    assert.ok(i < 40, `Only ${have} of ${text.length} keys arrived`);
    const next = text.slice(have, have + 8);
    sh(`input text '${next}'`);
    for (let k = 0; k < 10 && arrived() < have + next.length; k++) await sleep(500);
    have = arrived();
  }
  if (/mInputShown=true/.test(sh('dumpsys input_method'))) sh('input keyevent BACK'); // the keyboard on the screen covers the buttons
  await sleep(1000);
}
const front = () => sh('dumpsys activity activities').match(/(?:topResumedActivity|mResumedActivity)[=:].*?\{\S+ \S+ ([^ }]+)/)?.[1] ?? '';
const held = () => sh('dumpsys activity activities').match(/mLockTaskModeState=(\w+)/)?.[1] ?? '';
const suspended = (pkg) => /suspended=true/.test(sh(`dumpsys package ${pkg}`));
const booted = async () => { adb('wait-for-device'); await until('Android to start', () => sh('getprop sys.boot_completed').trim() === '1', 300000); };
const open = () => sh(`am start -n ${APP}/.ui.MainActivity`);
async function pin(button) {
  await tap('Parent PIN'); // the field in the dialog
  await type(PIN);
  await tap(button);
}

// --- The Hub ------------------------------------------------------------------------------------

const bin = path.join(root, 'daemon/target/debug');
let hub, cookie, log;
/** Keeps Android's log from the start. A restart ends it, so it is started again after one. */
function followLog() {
  log?.kill();
  log = spawn('adb', ['logcat', '-b', 'main,system,crash'], { stdio: ['ignore', fs.openSync(path.join(OUT, 'logcat.txt'), 'a'), 'ignore'] });
}
function ctl(...args) {
  const input = args.at(-1)?.input;
  if (input) args.pop();
  const r = spawnSync('sudo', [path.join(bin, 'vesperctl'), '--local', ...args], { encoding: 'utf8', input, timeout: 30000 });
  assert.equal(r.status, 0, `vesperctl ${args.join(' ')} failed: ${r.stderr}`);
  return r.stdout;
}
const json = (...args) => JSON.parse(ctl('--json', ...args)).data.payload;
async function web(method, route, body) {
  const r = await fetch(`http://127.0.0.1:8480${route}`, { method, body: body && JSON.stringify(body), headers: { 'X-Vesper-Requested-With': 'fetch', 'Content-Type': 'application/json', ...(cookie && { Cookie: cookie }) } });
  assert.equal(r.status, 200, `${method} ${route} -> ${r.status}`);
  cookie ??= r.headers.getSetCookie()[0]?.split(';')[0];
  const answer = await r.json();
  return answer.data?.payload ?? answer;
}
const requests = () => json('requests', 'list').requests;
const alex = () => json('status', '--user', 'alex').children[0];
const schedule = (mins, window = '00:00-23:59') => ctl('schedule', 'set', 'alex', '--weekday', String(mins), '--weekend', String(mins), '--window', window);
/** Stops the Hub meanwhile, so the tablet has only what it saved itself. */
async function withoutHub(fn) {
  spawnSync('sudo', ['pkill', '-STOP', '-x', 'vesperd']);
  try { await fn(); } finally {
    spawnSync('sudo', ['pkill', '-CONT', '-x', 'vesperd']);
    spawnSync('sudo', ['kill', '-CONT', String(hub.pid)]); // sudo stops together with its command
  }
}

before(async () => {
  hub = spawn('sudo', [path.join(bin, 'vesperd'), '--dry-run', '--headless', '--tick-secs', '1'], { stdio: ['ignore', fs.openSync(path.join(OUT, 'hub.log'), 'w'), fs.openSync(path.join(OUT, 'hub.err'), 'w')] });
  await until('the Hub', () => spawnSync('sudo', [path.join(bin, 'vesperctl'), '--local', 'ping']).status === 0);
  ctl('setup', 'claim-owner', '--display-name', 'Pat', '--tailscale-login', 'pat@example.com');
  ctl('pin', 'set', { input: `${PIN}\n` });
  ctl('setup', 'lan', '--enable');
  for (const [kid, uid] of [['alex', '2001'], ['leo', '2002']]) {
    ctl('kid', 'add', kid, '--uid', uid);
    ctl('schedule', 'set', kid, '--weekday', '120', '--weekend', '120', '--window', '00:00-23:59');
  }
  await until('sign-in', () => web('POST', '/api/auth/login', { pin: PIN }));
});
after(() => {
  log?.kill();
  spawnSync('sudo', ['pkill', '-x', 'vesperd']);
});

// --- Setting it up by cable, as the guide says -----------------------------------------------------

test('the guide\'s commands give Vesper control of the tablet', async () => {
  followLog();
  sh('settings put global hide_error_dialogs 1'); // a slow simulated tablet covers the app with "System UI isn't responding"
  sh('settings put system screen_off_timeout 1800000'); // only time with the screen on counts
  adb('install', '-r', apk('app'));
  assert.match(adb('shell', 'dpm', 'set-device-owner', `${APP}/.dpc.VesperAdminReceiver`), /Success/);
  adb('shell', 'appops', 'set', APP, 'GET_USAGE_STATS', 'allow');
  sh(`pm grant ${APP} android.permission.POST_NOTIFICATIONS`);
  open();
  await see('Device Owner');
  shot('not-paired');
  await until('factory reset to be off', () => /no_factory_reset/.test(sh('dumpsys device_policy')));
  assert.doesNotMatch(spawnSync('adb', ['uninstall', APP], { encoding: 'utf8' }).stdout, /Success/);
});

test('paired without a child, the tablet stays locked until a parent chooses one', async () => {
  const { sync_token } = await web('POST', '/api/sync/pairing', { device_name: 'test-tablet', kids: ['alex', 'leo'] });
  await tap('Paste Pairing JSON');
  const code = JSON.stringify({ hub_url: HUB, sync_token });
  await type(code);
  await see(code);
  await tap('Pair from JSON');
  await see('Who uses this tablet?');
  await until('the locked screen', () => /LockScreenActivity/.test(front()));
  await until('Android to hold it', () => held() === 'LOCKED');
  shot('no-child');
  sh('input keyevent HOME');
  await sleep(3000);
  assert.match(front(), /LockScreenActivity/, 'Home must not leave the locked screen');

  await tap('alex');
  await tap('Parent PIN');
  await type('000000');
  await tap('Choose alex');
  await sleep(3000);
  await tap('Cancel');
  await see(/Incorrect Parent PIN/);
  await tap('alex');
  await pin('Choose alex');
  await until('the locked screen to close', () => !/LockScreenActivity/.test(front()));
  open();
  await see(/^(2h 00m|1h 5\dm)$/);
  shot('chosen');
});

// --- Limits -------------------------------------------------------------------------------------

/** The clock, a simple app that every Android has and Vesper may close. */
let clock;
const rule = (action, daily_limit_mins = null) => web('POST', '/api/kids/alex/apps', { label: 'Test App', match_type: 'android_package', match_value: clock, action, daily_limit_mins });
const clearRules = async () => { for (const r of json('app', 'list', 'alex').rules) await web('DELETE', `/api/apps/${r.id}`); };

test('a blocked app closes, and opens again', async () => {
  clock = sh('pm list packages').match(/package:(com\.\S*deskclock)/)[1];
  await rule('block');
  await until('the app to be blocked', () => suspended(clock));
  sh(`monkey -p ${clock} -c android.intent.category.LAUNCHER 1`);
  await sleep(3000);
  assert.doesNotMatch(front(), new RegExp(clock));
  shot('blocked-app');
  sh('input keyevent BACK'); // closes Android's own notice
  await clearRules();
  await until('the app to be free', () => !suspended(clock));
});

test('an app with a time limit is counted, and stays closed while Vesper can\'t count it', async () => {
  await rule('limit', 1);
  sh(`monkey -p ${clock} -c android.intent.category.LAUNCHER 1`);
  await until('the app to open', () => front().includes(clock));
  await until('its minute to run out', () => suspended(clock), 150000);
  await clearRules();
  await rule('limit', 60);
  await until('the app to be free', () => !suspended(clock));
  sh(`appops set ${APP} GET_USAGE_STATS ignore`);
  await until('the app to close', () => suspended(clock));
  open();
  await see("App time can't be counted");
  shot('cannot-count');
  sh(`appops set ${APP} GET_USAGE_STATS allow`);
  await until('the app to be free again', () => !suspended(clock));
  await clearRules();
});

test('blocked browsers close, and a web link shows why', async () => {
  await web('POST', '/api/kids/alex/apps', { label: 'Web Browsers', match_type: 'category', match_value: 'browsers', action: 'block' });
  await until('a browser to be blocked', () => /suspended=true/.test(sh('for p in com.android.chrome org.chromium.webview_shell; do dumpsys package $p; done')));
  console.log(sh('am start -W -a android.intent.action.VIEW -c android.intent.category.BROWSABLE -d https://example.com 2>&1'));
  // Android shows its own box with Vesper's text for the default browser, and Vesper's page when there is none.
  await see(/^Blocked by Vesper|^WEB BROWSERS BLOCKED$/);
  shot('blocked-browser');
  sh('input keyevent BACK');
  await clearRules();
});

// --- The locked screen ----------------------------------------------------------------------------

test('the tablet locks when the daily time runs out, not before, and opens when there is more', async () => {
  open();
  const mins = Math.floor(alex().access.active_secs_today / 60) + 2; // one to two minutes more than were used
  schedule(mins);
  await see(/^[12]m$/); // what is left
  assert.doesNotMatch(front(), /LockScreenActivity/);
  shot('daily-time-nearly-gone');
  await until('the locked screen', () => /LockScreenActivity/.test(front()), 180000);
  await see(/^Daily screen time limit reached/);
  await until('Android to hold it', () => held() === 'LOCKED');
  shot('daily-time-gone');
  await until('the Hub to have counted all of it', () => alex().access.active_secs_today >= mins * 60);
  sh('input keyevent HOME');
  await sleep(3000);
  assert.match(front(), /LockScreenActivity/);
  schedule(120);
  await until('the lock to open', () => !/LockScreenActivity/.test(front()), 90000);
});

// Before the next one, because an unlock with the PIN also moves bedtime.
test('bedtime locks, and only the end of bedtime opens it', async () => {
  const h = (new Date().getUTCHours() + 12) % 24; // twelve hours from now
  const two = (n) => String(n).padStart(2, '0');
  const zone = Number(sh('date +%z').trim()) / 100;
  const at = (h + zone + 24) % 24;
  schedule(120, `${two(at)}:00-${two(at)}:30`);
  await see(/paused for downtime/, 90000);
  shot('bedtime');
  schedule(120);
  await until('the lock to open', () => !/LockScreenActivity/.test(front()), 90000);
});

test('a parent\'s lock holds the screen, and every button can be read and used', async () => {
  ctl('lock', 'alex');
  await see("TIME'S UP");
  await until('Android to hold it', () => held() === 'LOCKED');
  shot('locked');
  sh('input keyevent HOME');
  sh('input keyevent APP_SWITCH');
  await sleep(3000);
  assert.match(front(), /LockScreenActivity/);

  await tap('Ask Parent for Time');
  await tap('Send Request');
  await until('the request on the Hub', () => requests().length === 1);
  await see('Request Pending / Cooldown');
  shot('asked');
  for (const size of ['720x1280', '1280x720', null]) {
    sh(size ? `wm size ${size} && wm density 320` : 'wm size reset && wm density reset');
    await sleep(4000);
    await see("TIME'S UP");
    shot(`locked-${size ?? 'normal'}`);
    const button = find('Parent PIN');
    assert.ok(button && button.w > button.h, `"Parent PIN" is on one line at ${size ?? 'the normal size'}: ${JSON.stringify(button)}`);
  }
  await tap('Parent PIN');
  await pin('Unlock +30m');
  await until('the PIN to unlock', () => !/LockScreenActivity/.test(front()) && held() !== 'LOCKED');
  ctl('requests', 'deny', requests()[0].id);
});

// --- Restart, update and removal --------------------------------------------------------------------

test('after a restart the lock comes back by itself, also without the Hub', async () => {
  ctl('lock', 'alex');
  await see("TIME'S UP");
  await withoutHub(async () => {
    adb('reboot');
    await sleep(5000);
    await booted();
    followLog();
    sh('input keyevent WAKEUP; wm dismiss-keyguard');
    await until('the locked screen', () => /LockScreenActivity/.test(front()) && held() === 'LOCKED', 120000);
    shot('locked-after-restart');
  });
  ctl('unlock', 'alex');
  await until('the lock to open', () => !/LockScreenActivity/.test(front()), 90000);
});

test('an update keeps the pairing, the child, the limits and control of the tablet, also without the Hub', async () => {
  const version = () => Number(sh(`dumpsys package ${APP}`).match(/versionCode=(\d+)/)[1]);
  const tablets = () => json('sync', 'status').devices.filter((d) => d.platform === 'android');
  const [paired] = tablets(), old = version();
  assert.ok(paired);
  await rule('limit', 60);
  const mins = Math.floor(alex().active_app_limits[0].used_secs_today / 60) + 2; // one to two minutes more than were used
  await clearRules();
  await rule('limit', mins);
  open();
  await see(/^[12]m remaining$/);
  await withoutHub(async () => {
    const refused = spawnSync('adb', ['install', '-r', apk('other-key')], { encoding: 'utf8' });
    assert.match(refused.stdout + refused.stderr, /INSTALL_FAILED_UPDATE_INCOMPATIBLE/);
    assert.equal(version(), old);

    assert.match(adb('install', '-r', apk('newer')), /Success/);
    assert.equal(version(), old + 1);
    await until('Vesper to run again by itself', () => /VesperSpokeService/.test(sh(`dumpsys activity services ${APP}`)));
    open();
    await see(/^alex$/i);
    await see(/^[12]m remaining$/);
    shot('after-update');
    // Android keeps a closed app closed by itself, so only a limit that runs out now shows that Vesper still counts.
    assert.ok(!suspended(clock));
    sh(`monkey -p ${clock} -c android.intent.category.LAUNCHER 1`);
    await until('the app to open', () => front().includes(clock));
    await until('its time to run out', () => suspended(clock), 180000);
  });
  await until('the Hub to hear from the newer version', () => tablets().some((d) => d.version !== paired.version), 90000);
  assert.deepEqual(tablets().map((d) => d.device_id), [paired.device_id]);
  await clearRules();
  await until('the app to be free', () => !suspended(clock));
  await rule('block');
  await until('the app to be blocked', () => suspended(clock));
});

test('a parent can take Vesper off, and nothing stays blocked', async () => {
  open();
  await tap('Parent');
  await pin('Unlock Settings');
  await tap('Release Device Owner');
  shot('release');
  await tap('Release');
  await until('the app to be free', () => !suspended(clock));
  const policy = sh('dumpsys device_policy');
  assert.doesNotMatch(policy, new RegExp(`Device Owner:[\\s\\S]{0,200}${APP}`));
  assert.doesNotMatch(sh('dumpsys user'), /no_factory_reset|no_safe_boot/);
  assert.match(adb('uninstall', APP), /Success/);
});
