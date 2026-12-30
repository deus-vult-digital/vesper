// End-to-end household test: runs a real Hub and a real kid's laptop as two isolated "machines"
// (own hostname, accounts, /etc, /run and /var/lib, on a private network) and drives every feature
// through what families use: `vesperctl`, the Guardian Console HTTP API, pairing, sync and the login gate.
//
//   cargo build --manifest-path daemon/Cargo.toml && node tests/e2e.mjs
//
// Needs Linux, `sudo` and Node 22+. Nothing outside a temporary directory is changed.
// Mix versions to check upgrades: VESPER_HUB_BIN=<dir> and VESPER_KID_BIN=<dir> pick each machine's
// binaries, and VESPER_UPGRADE_BIN=<dir> restarts both machines on newer binaries at the end.

import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import os from 'node:os';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const self = fileURLToPath(import.meta.url);
const root = path.resolve(path.dirname(self), '..');
const defaultBin = path.join(root, 'daemon/target/debug');
const LAN_IP = '192.168.77.1';
const HUB_URL = `http://${LAN_IP}:8480`;
const PIN = '482915';
const OWNER = 'pat@example.com';

if (!process.env.VESPER_E2E_INNER) {
  const keep = ['VESPER_HUB_BIN', 'VESPER_KID_BIN', 'VESPER_UPGRADE_BIN'].filter((k) => process.env[k]).map((k) => `${k}=${path.resolve(process.env[k])}`);
  if (process.env.CI) keep.push('CI=1');
  const net = `ip link set lo up && ip link add home0 type dummy && ip addr add ${LAN_IP}/24 dev home0 && ip link set home0 up && exec "$@"`;
  const r = spawnSync('sudo', ['-n', 'env', 'VESPER_E2E_INNER=1', ...keep, 'unshare', '--net', 'bash', '-c', net, 'e2e', process.execPath, '--test-reporter=spec', self], { stdio: 'inherit' });
  process.exit(r.status ?? 1);
}

const PAM_PROBE = `
import ctypes, sys
pam = ctypes.CDLL("libpam.so.0")
conv, handle = (ctypes.c_void_p * 2)(), ctypes.c_void_p()
pam.pam_start(b"vesper-e2e", sys.argv[1].encode(), ctypes.byref(conv), ctypes.byref(handle))
print(pam.pam_acct_mgmt(handle, 0))
`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'vesper-e2e-'));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function until(what, fn, timeoutMs = 25000) {
  const end = Date.now() + timeoutMs;
  let last;
  while (Date.now() < end) {
    try { last = await fn(); if (last) return last; } catch (e) { last = e; }
    await sleep(150);
  }
  assert.fail(`Timed out waiting for ${what}; last: ${last instanceof Error ? last.message : JSON.stringify(last)}`);
}

class Machine {
  /** `address` gives it a network of its own, with a cable to this one. */
  constructor(name, users, binDir, daemonArgs, address) {
    Object.assign(this, { name, daemonArgs, address, dir: path.join(tmp, name) });
    for (const d of ['bin', 'home', 'lib']) fs.mkdirSync(path.join(this.dir, d), { recursive: true });
    execFileSync('cp', ['-a', '/etc', path.join(this.dir, 'etc')]);
    const accounts = users.map(([u, uid]) => `${u}:x:${uid}:${uid}::/home/${u}:/bin/bash\n`).join('');
    const admins = users.filter(([, , admin]) => admin).map(([u]) => u).join(',');
    fs.writeFileSync(path.join(this.dir, 'etc/hostname'), `${name}\n`);
    // Limits end at midnight, so results would depend on when this runs. Both machines are set to about 08:00.
    const ahead = new Date().getUTCHours() - 8;
    const behind = ahead > 12 ? ahead - 24 : ahead; // Etc/GMT+5 is five hours behind UTC
    fs.rmSync(path.join(this.dir, 'etc/localtime'), { force: true });
    fs.symlinkSync(`/usr/share/zoneinfo/Etc/GMT${behind > 0 ? '+' : ''}${behind || ''}`, path.join(this.dir, 'etc/localtime'));
    fs.writeFileSync(path.join(this.dir, 'etc/passwd'), `root:x:0:0:root:/root:/bin/bash\n${accounts}`);
    fs.writeFileSync(path.join(this.dir, 'etc/shadow'), ['root', ...users.map(([u]) => u)].map((u) => `${u}:*:20000:0:99999:7:::\n`).join(''));
    fs.writeFileSync(path.join(this.dir, 'etc/group'), `root:x:0:\nsudo:x:27:${admins}\n${users.map(([u, uid]) => `${u}:x:${uid}:\n`).join('')}`);
    for (const [u, uid] of users) { fs.mkdirSync(path.join(this.dir, 'home', u)); fs.chownSync(path.join(this.dir, 'home', u), uid, uid); }
    this.install(binDir);
    fs.writeFileSync(path.join(this.dir, 'bin/systemctl'), '#!/bin/sh\n', { mode: 0o755 });
    fs.cpSync(path.join(root, 'packaging'), path.join(this.dir, 'lib/src/packaging'), { recursive: true });
    const setup = `mount --bind ${this.dir}/bin /usr/local/bin && mount --bind ${this.dir}/etc /etc && mount --bind ${this.dir}/lib /var/lib && mount --bind ${this.dir}/home /home && mount -t tmpfs run /run && hostname ${name} && echo $$ > ${this.dir}/pid && exec sleep infinity`;
    this.keeper = spawn('unshare', ['--mount', '--uts', ...(address ? ['--net'] : []), 'bash', '-c', setup], { stdio: 'inherit' });
  }
  install(binDir) {
    for (const b of ['vesperd', 'vesperctl', 'vesper-pam-check']) {
      const dest = path.join(this.dir, 'bin', b);
      fs.rmSync(dest, { force: true });
      fs.copyFileSync(path.join(binDir, b), dest);
      fs.chmodSync(dest, 0o755);
    }
  }
  wrap(user, cmd) {
    const as = user === 'root' ? ['env', 'HOME=/root'] : ['setpriv', `--reuid=${user}`, `--regid=${user}`, '--init-groups', '--reset-env'];
    return ['nsenter', ['-t', this.pid, '-m', '-u', '-n', '--', ...as, ...cmd]];
  }
  async start() {
    this.pid ??= await until(`${this.name} to boot`, () => fs.existsSync(`${this.dir}/pid`) && fs.readFileSync(`${this.dir}/pid`, 'utf8').trim());
    if (this.address && !this.wired) {
      const inside = `nsenter -t ${this.pid} -n ip`;
      execFileSync('bash', ['-ec', `ip link add ${this.name} type veth peer name home0 netns ${this.pid}; ip link set ${this.name} up; ip route add ${this.address}/32 dev ${this.name} src ${LAN_IP}; ${inside} link set lo up; ${inside} addr add ${this.address}/24 dev home0; ${inside} link set home0 up`]);
      this.wired = true;
    }
    const log = fs.openSync(path.join(this.dir, 'vesperd.log'), 'a');
    this.daemon = spawn(...this.wrap('root', ['vesperd', ...(this.live ? [] : ['--dry-run']), '--tick-secs', '1', ...this.daemonArgs]), { stdio: ['ignore', log, log] });
    await until(`${this.name} vesperd`, () => this.run('root', ['vesperctl', '--local', 'ping']).code === 0);
  }
  async stop() {
    const exited = new Promise((r) => this.daemon.once('exit', r));
    this.daemon.kill('SIGTERM');
    await exited;
  }
  run(user, cmd, { input = '', env = {} } = {}) {
    const [bin, args] = this.wrap(user, ['env', ...Object.entries(env).map(([k, v]) => `${k}=${v}`), ...cmd]);
    const r = spawnSync(bin, args, { input, encoding: 'utf8', timeout: 30000 });
    return { code: r.status, out: r.stdout, err: r.stderr };
  }
  /** Runs vesperctl as `user`; returns its human output and fails the test when the command fails. */
  ctl(user, args, opts) {
    const r = this.run(user, ['vesperctl', ...args], opts);
    assert.equal(r.code, 0, `${this.name}/${user}: vesperctl ${args.join(' ')} failed: ${r.err}`);
    return r.out;
  }
  /** Same command with --json; returns the response payload. */
  json(user, args, opts) {
    const { data } = JSON.parse(this.ctl(user, ['--json', ...args], opts));
    return data.payload;
  }
  refused(user, args, pattern, opts) {
    const r = this.run(user, ['vesperctl', ...args], opts);
    assert.notEqual(r.code, 0, `${this.name}/${user}: vesperctl ${args.join(' ')} should have been refused`);
    assert.match(r.err, pattern);
  }
  login(user) { return this.run('root', ['vesper-pam-check', '--user', user]); }
  /** Asks the system's own PAM library whether `user` may log in; 0 means yes. */
  pamLogin(user) {
    fs.writeFileSync(path.join(this.dir, 'etc/pam.d/vesper-e2e'), 'account include common-account\n');
    return Number(this.run('root', ['python3', '-c', PAM_PROBE, user]).out);
  }
}

/** One HTTP request, over TCP or the Hub's Tailscale Serve socket. */
function request(method, url, { body, headers = {}, socketPath } = {}) {
  return new Promise((resolve, reject) => {
    const raw = body === undefined ? undefined : Buffer.isBuffer(body) ? body : JSON.stringify(body);
    const h = { ...(method === 'GET' ? {} : { 'X-Vesper-Requested-With': 'fetch', 'Content-Type': 'application/json', 'Content-Length': raw ? Buffer.byteLength(raw) : 0 }), ...headers };
    const req = http.request(url, { method, headers: h, socketPath }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => {
        const text = Buffer.concat(chunks).toString();
        let json;
        try { json = JSON.parse(text); } catch { /* not JSON */ }
        resolve({ status: res.statusCode, headers: res.headers, text, json });
      });
    });
    req.on('error', reject);
    req.end(raw);
  });
}

let hub, kid, cookie, fresh;
const movers = [];
/** Guardian Console call with the signed-in parent's session; fails the test unless it succeeds. */
async function web(method, route, body) {
  const r = await request(method, `http://127.0.0.1:8480${route}`, { body, headers: { Cookie: cookie } });
  assert.equal(r.status, 200, `${method} ${route} -> ${r.status} ${r.text.slice(0, 300)}`);
  return r.json?.data?.payload ?? r.json ?? r.text;
}
async function signIn() {
  const r = await until('console sign-in', async () => { const res = await request('POST', 'http://127.0.0.1:8480/api/auth/login', { body: { pin: PIN } }); return res.status === 200 && res; });
  cookie = r.headers['set-cookie'][0].split(';')[0];
}
const overviewKid = async (u) => (await web('GET', '/api/overview')).children.find((c) => c.status.child.username === u);
const laptopId = () => hub.json('pat', ['sync', 'status']).devices[0].device_id;
/** A parent checks the kid's laptop from the Hub; returns the finished job. */
async function healthCheck() {
  const { id } = hub.json('pat', ['maint', 'health-check', '--device', laptopId()]);
  return until('health check result', () => { const j = hub.json('pat', ['maint', 'log', id]); return j.status === 'succeeded' && j; }, 60000);
}
const kidStatus = (u = 'alex') => kid.json(u, ['--local', 'status']).children[0];

before(async () => {
  hub = new Machine('hub', [['pat', 3000, true]], process.env.VESPER_HUB_BIN || defaultBin, ['--headless']);
  kid = new Machine('kid-pc', [['sam', 3000, true], ['alex', 3001], ['leo', 3002]], process.env.VESPER_KID_BIN || defaultBin, ['--no-local-web', '--sync-interval-secs', '1']);
  await hub.start();
  await kid.start();
});

after(() => {
  for (const m of [hub, kid, fresh, ...movers]) { m?.daemon?.kill('SIGKILL'); m?.keeper?.kill('SIGKILL'); }
  if (process.exitCode && process.env.CI) for (const m of [hub, kid]) console.error(`--- ${m.name}\n${fs.readFileSync(`${m.dir}/vesperd.log`, 'utf8').slice(-4000)}`);
  fs.rmSync(tmp, { recursive: true, force: true });
});

// --- Setting up the Hub -------------------------------------------------------------------------

test('parent claims the Hub, sets a PIN and turns on Home Wi-Fi access', async () => {
  hub.refused('pat', ['setup', 'lan', '--enable'], /PIN/i);
  hub.ctl('pat', ['setup', 'claim-owner', '--display-name', 'Pat', '--tailscale-login', OWNER]);
  hub.refused('pat', ['pin', 'set'], /PIN/i, { input: '12\n' });
  hub.ctl('pat', ['pin', 'set'], { input: `${PIN}\n` });
  hub.ctl('pat', ['setup', 'lan', '--enable']);
  const s = hub.json('pat', ['setup', 'status']);
  assert.equal(s.owner.display_name, 'Pat');
  assert.equal(s.pin_configured, true);
  assert.equal(s.web_access.lan_enabled, true);
  assert.deepEqual(s.web_access.lan_urls, [HUB_URL]);
  await until('LAN console', async () => (await request('GET', `${HUB_URL}/api/pair/hub`)).status === 200);
});

test('parent signs in to the console with a PIN, or from the desktop with a one-time ticket', async () => {
  const base = 'http://127.0.0.1:8480';
  assert.equal((await request('GET', `${base}/api/overview`)).status, 401);
  assert.equal((await request('POST', `${base}/api/auth/login`, { body: { pin: '000000' } })).status, 401);
  const ok = await request('POST', `${base}/api/auth/login`, { body: { pin: PIN } });
  assert.equal(ok.status, 200);
  const pinCookie = ok.headers['set-cookie'][0];
  assert.match(pinCookie, /HttpOnly/);
  assert.match(pinCookie, /SameSite=Strict/);

  const { ticket } = hub.json('pat', ['setup', 'web-ticket']);
  const viaTicket = await request('POST', `${base}/api/auth/ticket`, { body: { ticket } });
  assert.equal(viaTicket.status, 200);
  assert.equal((await request('POST', `${base}/api/auth/ticket`, { body: { ticket } })).status, 401, 'a ticket works once');
  cookie = viaTicket.headers['set-cookie'][0].split(';')[0];
  assert.equal((await request('GET', `${base}/api/auth/status`, { headers: { Cookie: cookie } })).json.authenticated, true);

  const signedOut = pinCookie.split(';')[0];
  let streamEnded = false;
  const stream = http.get(`${base}/api/events`, { headers: { Cookie: signedOut } }, (res) => { res.resume(); res.on('end', () => { streamEnded = true; }); });
  await new Promise((resolve) => stream.on('response', resolve));
  await request('POST', `${base}/api/auth/logout`, { headers: { Cookie: signedOut } });
  await until('live updates end after sign out', () => streamEnded, 30_000);
  assert.equal((await request('GET', `${base}/api/overview`, { headers: { Cookie: signedOut } })).status, 401, 'sign out ends the session');
  assert.match(hub.ctl('pat', ['console-url', '--route', 'rules']), /^http:\/\/127\.0\.0\.1:8480\/.*ticket=.*rules/s);
});

test('console is served with its app files, and refuses cross-site calls', async () => {
  for (const [file, type] of [['/', 'text/html'], ['/app.js', 'javascript'], ['/app.css', 'text/css'], ['/sw.js', 'javascript'], ['/manifest.webmanifest', 'manifest'], ['/icon.svg', 'svg']]) {
    const r = await request('GET', `http://127.0.0.1:8480${file}`);
    assert.equal(r.status, 200, file);
    assert.ok(r.headers['content-type'].includes(type), `${file}: ${r.headers['content-type']}`);
  }
  const evil = await request('POST', 'http://127.0.0.1:8480/api/family/pause', { headers: { Cookie: cookie, Origin: 'https://evil.example' } });
  assert.equal(evil.status, 403);
});

test('Tailscale access lets in the owner and co-guardians only', async () => {
  const as = (login) => request('GET', 'http://hub/api/overview', { socketPath: `/proc/${hub.pid}/root/run/vesper/web.sock`, headers: login ? { 'Tailscale-User-Login': login } : {} });
  assert.equal((await as(OWNER)).status, 200);
  assert.equal((await as('robin@example.com')).status, 403);
  assert.equal((await as()).status, 403);
  hub.ctl('pat', ['setup', 'guardian', 'add', 'robin@example.com']);
  assert.equal((await as('robin@example.com')).status, 200);
  hub.ctl('pat', ['setup', 'guardian', 'remove', 'robin@example.com']);
  assert.equal((await as('robin@example.com')).status, 403);
  await web('POST', '/api/setup/guardians', { login: 'robin@example.com' });
  assert.equal((await as('robin@example.com')).status, 200);
  await web('DELETE', '/api/setup/guardians/robin%40example.com');
  assert.equal((await as('robin@example.com')).status, 403);
});

// --- Pairing the kid's laptop -------------------------------------------------------------------

const waiting = async () => (await web('GET', '/api/pair/unclaimed')).devices.find((d) => d.hostname === 'kid-pc');

test("a kid's new laptop shows up on the Hub, and can decline a claim", async () => {
  kid.ctl('sam', ['setup', 'join', HUB_URL]);
  const dev = await until('kid-pc to appear', waiting);
  assert.deepEqual(dev.candidate_users.filter((c) => !c.admin).map((c) => c.username).sort(), ['alex', 'leo']);
  if (!process.env.VESPER_HUB_BIN && !process.env.VESPER_KID_BIN) assert.deepEqual(dev.candidate_users.filter((c) => c.admin).map((c) => c.username), ['sam']);
  assert.match(hub.ctl('pat', ['sync', 'unclaimed']), process.env.VESPER_HUB_BIN ? /kid-pc/ : /^    Approve: vesperctl sync approve kid-pc\S* <6-digit-code>$/m);

  await web('POST', '/api/pair/challenge', { device_id: dev.device_id, kids: ['alex'], prefer_lan: true });
  const first = await until('claim prompt', () => { const c = kid.json('sam', ['setup', 'pair-code']); return c.code && c.challenge_hub_name && c; });
  assert.match(first.code.replace(/\D/g, ''), /^\d{6}$/);
  kid.ctl('sam', ['setup', 'pair-reject']);
  await sleep(1500);
  assert.equal(kid.json('sam', ['sync', 'status']).role, 'standalone');
  assert.equal(hub.json('pat', ['kid', 'list']).children.length, 0);
});

test('parent claims the laptop and approves on it; the kid is enrolled on both machines', async () => {
  const dev = await until('kid-pc to appear', waiting);
  if (!process.env.VESPER_HUB_BIN && !process.env.VESPER_KID_BIN) {
    await web('POST', '/api/pair/challenge', { device_id: dev.device_id, kids: [], kids_chosen: true, prefer_lan: true });
    await until("the Hub's reason on the laptop", () => /The Hub says: Choose your child's account/.test(kid.run('sam', ['vesperctl', 'setup', 'pair-accept']).err));
    assert.equal(kid.json('sam', ['sync', 'status']).role, 'standalone');
  }
  await web('POST', '/api/pair/challenge', { device_id: dev.device_id, device_name: "Alex's Laptop", kids: ['alex'], prefer_lan: true });
  await until('laptop to accept', () => kid.run('sam', ['vesperctl', 'setup', 'pair-accept']).code === 0);
  await until('laptop to become a Spoke', () => kid.json('sam', ['sync', 'status']).role === 'spoke');
  const [d] = await until('first sync', () => { const { devices } = hub.json('pat', ['sync', 'status']); return devices.length && devices; });
  assert.equal(d.device_name, "Alex's Laptop");
  // Laptops set up before v0.18.2 are known by their hostname.
  if (!process.env.VESPER_KID_BIN) assert.match(d.device_id, /^kid-pc-[0-9a-f]{6}$/, 'laptops that share a hostname must not share an id');
  assert.deepEqual(hub.json('pat', ['kid', 'list']).children.map((c) => c.username), ['alex']);
  assert.deepEqual(kid.json('sam', ['kid', 'list']).children.map((c) => c.username), ['alex']);
});

test('the laptop can be unpaired and paired again with the 6-digit code', async () => {
  kid.ctl('sam', ['setup', 'unpair']);
  assert.equal(kid.json('sam', ['sync', 'status']).role, 'standalone');
  kid.ctl('sam', ['setup', 'join', HUB_URL]);
  const dev = await until('kid-pc to reappear', waiting);
  await web('POST', '/api/pair/challenge', { device_id: dev.device_id, kids: ['alex', 'leo'], prefer_lan: true });
  const { code } = await until('claim prompt', () => { const c = kid.json('sam', ['setup', 'pair-code']); return c.code && c.challenge_hub_name && c; });
  const digits = code.replace(/\D/g, '');
  const wrong = digits === '111111' ? '222222' : '111111';
  hub.refused('pat', ['sync', 'approve', dev.device_id, wrong, '--kid', 'alex', '--lan'], /code/i);
  await until('approval', () => hub.run('pat', ['vesperctl', 'sync', 'approve', dev.device_id, digits, '--kid', 'alex', '--kid', 'leo', '--lan']).code === 0);
  await until('laptop to become a Spoke', () => kid.json('sam', ['sync', 'status']).role === 'spoke');
  await until('both kids on the laptop', () => kid.json('sam', ['kid', 'list']).children.length === 2);
});

// --- Screen time --------------------------------------------------------------------------------

test('schedules set by command or console reach the laptop', async () => {
  hub.ctl('pat', ['schedule', 'set', 'alex', '--weekday', '120', '--weekend', '120', '--window', '00:00-23:59']);
  assert.equal(hub.json('pat', ['schedule', 'show', 'alex']).schedules[0].daily_limit_mins, 120);
  assert.match(hub.ctl('pat', ['schedule', 'show', 'alex']), /120/);
  hub.refused('pat', ['schedule', 'set', 'alex', '--weekday', '1441'], /1440/);
  await web('PUT', '/api/kids/leo/schedule', { schedules: [{ day_mask: 127, daily_limit_mins: null, allowed_windows: [] }] });
  assert.equal(hub.json('pat', ['schedule', 'show', 'leo']).schedules[0].daily_limit_mins, null);
  // New children start with a bedtime, so what the laptop allows at this hour depends on the new schedules.
  await until('new schedules on laptop', () => kidStatus('alex').access.allowed && kidStatus('alex').access.daily_limit_secs === 7200 && kidStatus('leo').access.allowed && kidStatus('leo').access.daily_limit_secs == null);
});

test('lock and unlock stop and restore access and login on the laptop', async () => {
  assert.equal(kid.login('alex').code, 0);
  hub.ctl('pat', ['lock', 'alex', '--minutes', '60']);
  await until('lock on laptop', () => !kidStatus().access.allowed);
  const denied = kid.login('alex');
  assert.equal(denied.code, 1, 'login gate must refuse a locked child');
  assert.ok(denied.err.trim(), 'and say why');
  assert.equal(kid.login('leo').code, 0, 'other children are unaffected');
  assert.equal(kid.login('sam').code, 0, 'parents are never blocked');
  assert.equal(kid.login('root').code, 0);
  hub.ctl('pat', ['unlock', 'alex']);
  await until('unlock on laptop', () => kidStatus().access.allowed);
  assert.equal(kid.login('alex').code, 0);

  await web('POST', '/api/kids/alex/lock', { minutes: 5 });
  assert.equal((await overviewKid('alex')).status.access.allowed, false);
  await web('POST', '/api/kids/alex/unlock');
  assert.equal((await overviewKid('alex')).status.access.allowed, true);
});

test('Pause All and Resume cover every child', async () => {
  hub.ctl('pat', ['pause', '--minutes', '30', '--reason', 'Dinner']);
  await until('both paused', () => !kidStatus('alex').access.allowed && !kidStatus('leo').access.allowed);
  hub.ctl('pat', ['resume']);
  await until('both resumed', () => kidStatus('alex').access.allowed && kidStatus('leo').access.allowed);
  await web('POST', '/api/family/pause', { minutes: 5 });
  assert.equal((await overviewKid('leo')).status.access.allowed, false);
  await web('POST', '/api/family/resume');
  assert.equal((await overviewKid('leo')).status.access.allowed, true);
});

test('at the usual sync interval, a lock arrives at once, and shows as on only when the laptop says so', { skip: (process.env.VESPER_HUB_BIN || process.env.VESPER_KID_BIN) && 'older versions sync every 30 seconds' }, async () => {
  const args = kid.daemonArgs;
  kid.daemonArgs = args.filter((a) => !['--sync-interval-secs', '1'].includes(a));
  // Nobody is signed in on this laptop, so a lock is on as soon as the laptop knows about it.
  const loginctl = path.join(kid.dir, 'bin/loginctl');
  fs.writeFileSync(loginctl, '#!/bin/sh\n', { mode: 0o755 });
  const waiting = () => until('an open request', () => spawnSync('pgrep', ['-f', 'api/sync/wai[t]']).status === 0);
  await sleep(1500); // Past the sync that Resume started. One that stops in the middle of it shows as offline after two minutes.
  await waiting();
  await kid.stop();
  const devices = async () => (await overviewKid('alex')).status.lock_devices;
  await web('POST', '/api/kids/alex/lock', { minutes: 60 });
  assert.deepEqual((await devices()).map((d) => [d.device_name, d.done]), [['kid-pc', false]], 'a stopped laptop has locked nothing');
  // Its last request ended with it, so the Hub soon counts it as offline.
  await until('the laptop to show as offline', async () => (await devices()).every((d) => !d.online), 60_000);
  await kid.start();
  await until('the lock to be confirmed', async () => (await devices()).every((d) => d.online && d.done));
  await waiting();
  for (const [route, allowed] of [['/api/kids/alex/unlock', true], ['/api/family/pause', false], ['/api/family/resume', true]]) {
    await web('POST', route, {});
    await until(`${route} on the laptop`, () => kidStatus().access.allowed === allowed, 6000);
    await until(`${route} confirmed`, async () => (await devices()).every((d) => d.done), 6000);
    await sleep(1500);
  }
  fs.rmSync(loginctl);
  kid.daemonArgs = args;
  await kid.stop();
  await kid.start();
});

test('extra time, Time Bank and No School Today', async () => {
  const before = kidStatus().access.remaining_secs;
  hub.ctl('pat', ['grant', 'alex', '30', '--reason', 'Chores']);
  await until('+30m on laptop', () => kidStatus().access.remaining_secs > before + 1700);
  await web('POST', '/api/kids/alex/grant', { minutes: 10 });
  await until('+10m more', () => kidStatus().access.remaining_secs > before + 2300);

  hub.ctl('pat', ['bank', 'add', 'alex', '25', '--reason', 'Dishes']);
  await web('POST', '/api/kids/alex/bank/adjust', { delta_mins: 5 });
  await until('30m banked', () => kidStatus().time_bank_mins === 30);
  kid.ctl('alex', ['bank', 'redeem', '10']);
  await until('redemption on Hub', async () => (await overviewKid('alex')).status.time_bank_mins === 20);
  kid.refused('alex', ['bank', 'redeem', '100'], /bank|balance|minutes/i);
  await web('POST', '/api/kids/alex/bank/redeem', { minutes: 5 });
  assert.equal((await overviewKid('alex')).status.time_bank_mins, 15);

  hub.ctl('pat', ['holiday', 'alex']);
  assert.equal((await overviewKid('alex')).status.holiday_today, true);
  await until('holiday on laptop', () => kidStatus().holiday_today === true);
  hub.ctl('pat', ['holiday', 'alex', '--off']);
  await web('POST', '/api/family/holiday', { enabled: true });
  assert.equal((await overviewKid('leo')).status.holiday_today, true);
  await web('POST', '/api/kids/leo/holiday', { enabled: false });
  assert.equal((await overviewKid('leo')).status.holiday_today, false);
  await web('POST', '/api/family/holiday', { enabled: false });
});

test('Focus Mode now and on a schedule', async () => {
  hub.ctl('pat', ['focus', 'alex', '45', '--pause-budget', '--reason', 'Homework']);
  await until('focus on laptop', () => kidStatus().focus_mode?.active);
  hub.ctl('pat', ['focus', 'alex', '--off']);
  await until('focus off', () => !kidStatus().focus_mode?.active);
  await web('POST', '/api/kids/alex/focus', { minutes: 10 });
  assert.equal((await overviewKid('alex')).status.focus_mode.active, true);
  await web('POST', '/api/kids/alex/focus', {});

  hub.ctl('pat', ['focus-window', 'add', 'alex', 'Homework', '15:30-17:00', '--days', 'weekdays']);
  await web('POST', '/api/kids/alex/focus-windows', { label: 'Reading', window: '19:00-19:30', day_mask: 127 });
  const { windows } = hub.json('pat', ['focus-window', 'list', 'alex']);
  assert.deepEqual(windows.map((w) => [w.label, w.day_mask]).sort(), [['Homework', 31], ['Reading', 127]]);
  hub.ctl('pat', ['focus-window', 'remove', windows[0].id]);
  await web('DELETE', `/api/focus-windows/${windows[1].id}`);
  assert.equal(hub.json('pat', ['focus-window', 'list', 'alex']).windows.length, 0);
});

// --- Requests and the Parent PIN ----------------------------------------------------------------

test('a kid asks for time; the parent approves or declines from the Hub', async () => {
  kid.ctl('alex', ['requests', 'submit', '15', '--note', 'Almost done']);
  kid.refused('alex', ['requests', 'submit', '15'], /pending|already/i);
  const req = await until('request on Hub', () => hub.json('pat', ['requests', 'list']).requests[0]);
  assert.equal(req.note, 'Almost done');
  const before = kidStatus().access.remaining_secs;
  hub.ctl('pat', ['requests', 'approve', req.id, '--minutes', '20']);
  await until('20m granted on laptop', () => kidStatus().access.remaining_secs > before + 1100);
  kid.refused('alex', ['requests', 'submit', '15'], /minutes|again|wait|expire/i);

  kid.ctl('leo', ['requests', 'submit', '30', '--kind', 'unlock-app', '--target', 'steam:413150']);
  const second = await until('second request', () => hub.json('pat', ['requests', 'list']).requests[0]);
  assert.equal(second.target, 'steam:413150');
  await web('POST', `/api/requests/${second.id}/resolve`, { approve: false });
  assert.equal(hub.json('pat', ['requests', 'list']).requests.length, 0);
  assert.equal(hub.json('pat', ['requests', 'list', '--all']).requests.find((r) => r.id === second.id).status, 'denied');
  await until('decline on laptop', () => !kidStatus('leo').pending_requests && kid.run('leo', ['vesperctl', 'requests', 'submit', '5']).code === 0);
  const third = await until('third request', () => hub.json('pat', ['requests', 'list']).requests[0]);
  hub.ctl('pat', ['requests', 'deny', third.id]);
});

test("the Parent PIN works on the kid's laptop, and wrong PINs lock out", async () => {
  hub.ctl('pat', ['lock', 'alex']);
  await until('lock on laptop', () => !kidStatus().access.allowed);
  kid.refused('alex', ['pin', 'unlock', '--minutes', '15'], /PIN/i, { input: '000000\n' });
  kid.ctl('alex', ['pin', 'unlock', '--minutes', '15'], { input: `${PIN}\n` });
  await until('unlocked by PIN', () => kidStatus().access.allowed);
  await until('PIN unlock known to Hub', async () => (await overviewKid('alex')).status.access.allowed);
  for (let i = 0; i < 3; i++) kid.run('leo', ['vesperctl', 'pin', 'unlock', '--minutes', '15'], { input: '000000\n' });
  kid.refused('leo', ['pin', 'unlock', '--minutes', '15'], /too many|try again/i, { input: `${PIN}\n` });
  hub.ctl('pat', ['unlock', 'alex']);
});

test('a child cannot use any parent command, on either machine', () => {
  for (const args of [['grant', 'alex', '30'], ['unlock', 'alex'], ['kid', 'remove', 'alex'], ['schedule', 'set', 'alex', '--weekday', 'unlimited'], ['setup', 'unpair'], ['setup', 'web-ticket'], ['token', 'create', 'x'], ['audit'], ['requests', 'list'], ['app', 'remove', 'x'], ['maint', 'reboot'], ['backup', 'export'], ['status', '--user', 'leo']]) {
    kid.refused('alex', args, /forbidden|admin|cannot|another/i);
  }
  kid.refused('alex', ['pin', 'set'], /forbidden|admin/i, { input: '111111\n' });
});

// --- Apps, websites and activity ----------------------------------------------------------------

test('app rules by command and console reach the laptop', async () => {
  hub.ctl('pat', ['app', 'block', 'alex', 'flatpak:com.discordapp.Discord', '--label', 'Discord']);
  hub.ctl('pat', ['app', 'limit', 'alex', 'category:games', '60', '--days', 'weekends', '--window', '14:00-20:00']);
  hub.ctl('pat', ['app', 'allow', 'alex', 'steam:413150', '--label', 'Stardew Valley']);
  await web('POST', '/api/kids/alex/apps', { label: 'Tablet Game', match_type: 'android_package', match_value: 'com.example.game', action: 'block' });
  const shape = (rs) => rs.map((r) => [r.label, r.match_type, r.match_value, r.action, r.daily_limit_mins ?? null, r.allowed_day_mask ?? null]).sort();
  const rules = hub.json('pat', ['app', 'list', 'alex']).rules;
  assert.deepEqual(shape(rules), [
    ['Category: games', 'category', 'games', 'limit', 60, 96],
    ['Discord', 'flatpak', 'com.discordapp.Discord', 'block', null, null],
    ['Stardew Valley', 'steam_app_id', '413150', 'allow', null, null],
    ['Tablet Game', 'android_package', 'com.example.game', 'block', null, null],
  ]);
  await until('rules on laptop', () => { assert.deepEqual(shape(kid.json('alex', ['app', 'list', 'alex']).rules), shape(rules)); return true; });
  hub.ctl('pat', ['app', 'remove', rules.find((r) => r.label === 'Discord').id]);
  await web('DELETE', `/api/apps/${rules.find((r) => r.label === 'Tablet Game').id}`);
  await until('removal on laptop', () => kid.json('alex', ['app', 'list', 'alex']).rules.length === 2);
  hub.ctl('pat', ['grant', 'alex', '30', '--kind', 'app-unlock', '--target', 'steam:413150']);
  assert.ok(Array.isArray((await web('GET', '/api/apps/installed')).apps));
  hub.ctl('pat', ['app', 'discover']);
  hub.ctl('pat', ['app', 'usage', 'alex']);
});

test('web filters and website rules reach the laptop', async () => {
  hub.ctl('pat', ['web', 'set', 'alex', '--dns', '1.1.1.3', '--dns-hostname', 'family.cloudflare-dns.com', '--block', 'tiktok.com']);
  hub.refused('pat', ['web', 'set', 'alex', '--dns', '1.1.1.3; reboot'], /dns/i);
  await until('filter on laptop', () => kid.json('alex', ['web', 'show', 'alex']).policy.dns_server === '1.1.1.3');
  const { policy } = await web('GET', '/api/kids/alex/web-filter');
  assert.deepEqual([policy.dns_hostname, policy.blocked_domains], ['family.cloudflare-dns.com', ['tiktok.com']]);
  await web('PUT', '/api/kids/alex/web-filter', { ...policy, blocked_domains: ['tiktok.com', 'reddit.com'] });
  assert.equal(hub.json('pat', ['web', 'show', 'alex']).policy.blocked_domains.length, 2);

  await web('POST', '/api/kids/alex/web-rules', { domain: 'https://www.youtube.com/', action: 'limit', daily_limit_mins: 30 });
  await web('POST', '/api/kids/alex/web-rules', { domain: 'roblox.com', action: 'pause', pause_mins: 60 });
  const rules = (await web('GET', '/api/kids/alex/web-rules')).rules;
  assert.deepEqual(rules.map((r) => [r.domain, r.action, r.daily_limit_mins ?? null]).sort(), [['roblox.com', 'pause', null], ['youtube.com', 'limit', 30]]);
  await web('DELETE', `/api/web-rules/${rules[0].id}`);
  assert.equal((await web('GET', '/api/kids/alex/web-rules')).rules.length, 1);
});

test('activity reports, CSV export and the audit log', async () => {
  assert.equal(hub.json('pat', ['report', 'alex', '--days', '7']).days.length > 0, true);
  const all = await web('GET', '/api/activity/report?days=7');
  assert.deepEqual(Object.keys(all.children).sort(), ['alex', 'leo']);
  assert.ok((await web('GET', '/api/kids/alex/report?days=7')).report);
  assert.ok((await web('GET', '/api/kids/alex/web-activity?days=7')).domains);
  assert.match(await web('GET', '/api/activity/report.csv?days=7'), /^child,username,date,/);
  assert.match(await web('GET', '/api/kids/alex/report.csv?days=7'), /^date,active_minutes,/);
  const actions = hub.json('pat', ['audit', '--limit', '200']).entries.map((e) => e.action);
  for (const a of ['owner_claimed', 'web_policy_updated', 'app_rule_removed', 'focus_window_removed']) assert.ok(actions.includes(a), `audit log is missing ${a}: ${[...new Set(actions)]}`);
});

test('live updates stream to the console and to vesperctl watch', async () => {
  const got = { sse: '', watch: '' };
  const req = http.get('http://127.0.0.1:8480/api/events', { headers: { Cookie: cookie } }, (res) => res.on('data', (c) => { got.sse += c; }));
  const watch = spawn(...hub.wrap('pat', ['vesperctl', 'watch']));
  watch.stdout.on('data', (c) => { got.watch += c; });
  const childWatch = spawn(...kid.wrap('leo', ['vesperctl', 'watch']));
  let leoSaw = '';
  childWatch.stdout.on('data', (c) => { leoSaw += c; });
  await sleep(700);
  kid.run('leo', ['vesperctl', 'requests', 'submit', '5']);
  hub.ctl('pat', ['lock', 'alex', '--minutes', '1']);
  await until('both streams', () => got.sse.includes('"username":"alex"') && got.watch.includes('"username":"alex"'));
  await until('lock on laptop', () => !kidStatus().access.allowed);
  hub.ctl('pat', ['unlock', 'alex']);
  await until('unlock on laptop', () => kidStatus().access.allowed);
  req.destroy(); watch.kill(); childWatch.kill();
  assert.ok(!leoSaw.includes('"username":"alex"'), "a child must not see a sibling's events");
});

// --- Alerts, updates, screen assist, Local AI ---------------------------------------------------

test('alert settings save, and test alerts and the weekly summary are delivered', async () => {
  const seen = [];
  const sink = http.createServer((q, s) => { let b = ''; q.on('data', (c) => { b += c; }); q.on('end', () => { seen.push(b); s.end('ok'); }); });
  await new Promise((r) => sink.listen(9099, LAN_IP, r));
  const cfg = await web('GET', '/api/settings/notifications');
  if (!process.env.VESPER_HUB_BIN) assert.ok(cfg.on_requests && cfg.on_security_alerts, 'on until a parent turns them off');
  await web('PUT', '/api/settings/notifications', { ...cfg, webhook_url: `http://${LAN_IP}:9099/family` });
  await web('POST', '/api/settings/notifications/test');
  await web('POST', '/api/settings/notifications/digest');
  await until('two alerts', () => seen.length >= 2);
  assert.match(seen.join('\n'), /alex/i, 'the weekly summary names each child');
  await web('PUT', '/api/settings/notifications', cfg);
  sink.close();
});

test("a parent's phone gets encrypted alerts until it or the parent is removed", { skip: process.env.VESPER_HUB_BIN && 'older Hubs have no phone alerts' }, async () => {
  // A stand-in for Google's push service at its real address, trusted only by this Hub.
  const files = path.join(tmp, 'push');
  execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-nodes', '-days', '2', '-subj', '/CN=fcm.googleapis.com', '-addext', 'subjectAltName=DNS:fcm.googleapis.com', '-keyout', `${files}.key`, '-out', `${files}.crt`], { stdio: 'ignore' });
  fs.appendFileSync(path.join(hub.dir, 'etc/hosts'), `\n${LAN_IP} fcm.googleapis.com\n`);
  fs.appendFileSync(path.join(hub.dir, 'etc/ssl/certs/ca-certificates.crt'), fs.readFileSync(`${files}.crt`));
  const got = [];
  let answer = 201;
  const push = https.createServer({ key: fs.readFileSync(`${files}.key`), cert: fs.readFileSync(`${files}.crt`) }, (q, s) => {
    const chunks = [];
    q.on('data', (c) => chunks.push(c));
    q.on('end', () => { got.push({ path: q.url, headers: q.headers, body: Buffer.concat(chunks) }); s.writeHead(answer).end(); });
  });
  await new Promise((r) => push.listen(443, LAN_IP, r));

  const route = '/api/settings/notifications/phones';
  const tailscale = (login, method, url, body) => request(method, `http://hub${url}`, { body, socketPath: `/proc/${hub.pid}/root/run/vesper/web.sock`, headers: { 'Tailscale-User-Login': login } });
  const phone = () => { const keys = crypto.createECDH('prime256v1'); keys.generateKeys(); return { keys, auth: crypto.randomBytes(16) }; };
  const subscription = (p, name) => ({ name, endpoint: `https://fcm.googleapis.com/fcm/send/${name}`, keys: { p256dh: p.keys.getPublicKey('base64url'), auth: p.auth.toString('base64url') } });
  /** Opens an alert the way a phone does (RFC 8291). */
  const open = (p, { body }) => {
    const hkdf = (secret, salt, info, n) => Buffer.from(crypto.hkdfSync('sha256', secret, salt, info, n));
    const salt = body.subarray(0, 16), sender = body.subarray(21, 86), sealed = body.subarray(86, -16);
    const secret = hkdf(p.keys.computeSecret(sender), p.auth, Buffer.concat([Buffer.from('WebPush: info\0'), p.keys.getPublicKey(), sender]), 32);
    const d = crypto.createDecipheriv('aes-128-gcm', hkdf(secret, salt, 'Content-Encoding: aes128gcm\0', 16), hkdf(secret, salt, 'Content-Encoding: nonce\0', 12));
    d.setAuthTag(body.subarray(-16));
    const text = Buffer.concat([d.update(sealed), d.final()]);
    return JSON.parse(text.subarray(0, text.lastIndexOf(2)));
  };
  const ask = async (note) => {
    // Refused until the last answer reaches the laptop.
    await until('the laptop to ask', () => kid.run('leo', ['vesperctl', 'requests', 'submit', '15', '--note', note]).code === 0);
    const r = await until('the request', async () => (await web('GET', '/api/overview')).pending_requests.find((x) => x.note === note));
    await web('POST', `/api/requests/${r.id}/resolve`, { approve: false });
  };

  try {
    const pat = phone(), robin = phone();
    await web('POST', '/api/setup/guardians', { login: 'robin@example.com' });
    const { key } = (await tailscale(OWNER, 'GET', route)).json;
    assert.equal((await tailscale('kid@example.com', 'POST', route, subscription(pat, 'kid'))).status, 403);
    const wifi = await request('POST', `http://127.0.0.1:8480${route}`, { body: subscription(pat, 'wifi'), headers: { Cookie: cookie } });
    assert.equal(wifi.status, 400);
    assert.match(wifi.json.error, /Tailscale/);
    const elsewhere = await tailscale(OWNER, 'POST', route, { ...subscription(pat, 'x'), endpoint: `https://${LAN_IP}/x` });
    assert.equal(elsewhere.status, 400, 'the Hub calls only the push services browsers use');
    assert.equal(got.length, 0);

    // Turning alerts on sends the first one.
    assert.equal((await tailscale(OWNER, 'POST', route, subscription(pat, 'pat'))).status, 200);
    assert.equal(open(pat, got[0]).title, 'Alerts are on');
    assert.equal((await tailscale('robin@example.com', 'POST', route, subscription(robin, 'robin'))).status, 200);
    const [, jwt, k] = got[0].headers.authorization.match(/^vapid t=(\S+), k=(\S+)$/);
    assert.equal(k, key, 'signed with the key the phone was given');
    const [head, claims, sig] = jwt.split('.'), point = Buffer.from(k, 'base64url');
    const signer = crypto.createPublicKey({ format: 'jwk', key: { kty: 'EC', crv: 'P-256', x: point.subarray(1, 33).toString('base64url'), y: point.subarray(33).toString('base64url') } });
    assert.ok(crypto.verify('sha256', Buffer.from(`${head}.${claims}`), { key: signer, dsaEncoding: 'ieee-p1363' }, Buffer.from(sig, 'base64url')));
    const { aud, exp } = JSON.parse(Buffer.from(claims, 'base64url'));
    assert.equal(aud, 'https://fcm.googleapis.com');
    assert.ok(exp * 1000 - Date.now() < 24 * 3600e3 && exp * 1000 > Date.now());

    // A request reaches both parents, without the child's own words.
    for (const r of (await web('GET', '/api/overview')).pending_requests) await web('POST', `/api/requests/${r.id}/resolve`, { approve: false });
    got.length = 0;
    await ask('my secret reason');
    await until('both phones', () => got.length === 2);
    const to = (name) => got.find((g) => g.path.endsWith(name));
    for (const [p, name] of [[pat, 'pat'], [robin, 'robin']]) {
      const alert = open(p, to(name));
      assert.match(alert.title, /^Leo asked for \+15m$/);
      assert.equal(alert.route, 'requests');
      assert.doesNotMatch(JSON.stringify(alert), /secret/);
    }
    assert.throws(() => open(robin, to('pat')), 'one phone cannot open the alert of another');
    assert.equal(to('pat').body.length, to('robin').body.length);

    // Removing a parent stops their phone at once.
    got.length = 0;
    await web('DELETE', '/api/setup/guardians/robin%40example.com');
    await ask('after removal');
    await until('the remaining phone', () => got.length > 0);
    await sleep(500);
    assert.deepEqual(got.map((g) => g.path), ['/fcm/send/pat']);
    await web('POST', '/api/setup/guardians', { login: 'robin@example.com' });
    assert.deepEqual((await web('GET', route)).phones.map((p) => p.name), ['pat'], 'adding the parent again does not bring the phone back');
    await web('DELETE', '/api/setup/guardians/robin%40example.com');

    // The push service says the phone is gone.
    answer = 410;
    await web('POST', '/api/settings/notifications/test');
    assert.deepEqual((await web('GET', route)).phones, []);
    answer = 503;
    assert.equal((await tailscale(OWNER, 'POST', route, subscription(pat, 'pat'))).status, 400);
    assert.deepEqual((await web('GET', route)).phones, [], 'not on unless a first alert went out');

    answer = 201;
    const { id } = (await tailscale(OWNER, 'POST', route, subscription(pat, 'pat'))).json;
    assert.equal((await tailscale(OWNER, 'DELETE', `${route}/${id}`)).status, 200);
    assert.deepEqual((await web('GET', route)).phones, []);
  } finally { push.close(); push.closeAllConnections(); }
});

test('updates, installs and restarts run on the Hub and on the laptop', async () => {
  const device = hub.json('pat', ['sync', 'status']).devices[0].device_id;
  hub.refused('pat', ['maint', 'install', 'blender; reboot'], /package/i);
  const jobs = [
    hub.json('pat', ['maint', 'check', '--device', device]),
    hub.json('pat', ['maint', 'update', '--device', device]),
    hub.json('pat', ['maint', 'install', 'blender', '--device', device]),
    hub.json('pat', ['maint', 'remove', 'blender', '--device', device]),
    await web('POST', '/api/maint/jobs', { device_id: device, action: 'install_package', source: 'flatpak', package_name: 'org.gimp.GIMP' }),
    hub.json('pat', ['maint', 'reboot', '--device', device]),
  ];
  for (const job of jobs) {
    let seen;
    await until(`${job.action} on laptop`, () => { seen = hub.json('pat', ['maint', 'log', job.id]); return seen.status === 'succeeded'; }, 60000).catch((e) => assert.fail(`${e.message} ${JSON.stringify(seen)}`));
  }
  assert.equal((await web('GET', `/api/maint/jobs/${jobs[0].id}`)).status, 'succeeded');
  assert.match(hub.ctl('pat', ['maint', 'status']), /Laptop|kid-pc/);
  hub.ctl('pat', ['maint', 'check-release']);
  await web('POST', '/api/maint/check-release');
  hub.ctl('pat', ['maint', 'update-all', '--all']);
  await web('POST', '/api/maint/update-all', { only_outdated: true });
  hub.ctl('pat', ['maint', 'auto-update', '--enable']);
  assert.equal((await web('GET', '/api/maint')).release.auto_update.enabled, true);
  await web('POST', '/api/maint/auto-update', { enabled: false });
  assert.equal(hub.json('pat', ['maint', 'status']).release.auto_update.enabled, false);
});

test('screen assist keys reach only the chosen child on the laptop', async () => {
  const key = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBx7hzWkYl5lH0QO4n2m3cYqgkzV0p7oJ9c1v8w2x3y4 pat';
  hub.ctl('pat', ['remote', 'key', 'add', 'Pat', key]);
  hub.ctl('pat', ['remote', 'enable', 'alex']);
  await until('assist enabled on laptop', () => kid.json('sam', ['remote', 'status']).children.find((c) => c.username === 'alex')?.enabled);
  const remote = await web('GET', '/api/remote');
  assert.equal(remote.children.find((c) => c.username === 'leo').enabled, false);
  assert.equal(remote.keys.length, 1);
  if (!process.env.VESPER_HUB_BIN && !process.env.VESPER_KID_BIN) {
    const [pc] = remote.children.find((c) => c.username === 'alex').computers;
    assert.match(pc.problem, /^kid-pc can't share its screen yet: Gliff isn't installed/, 'the laptop says what it lacks');
    hub.refused('pat', ['remote', 'view', 'alex'], /isn't using a computer|can't share its screen/);
  }
  kid.ctl('alex', ['remote', 'session-start', '--guardian', 'Pat']);
  assert.equal(kidStatus().active_remote_session?.guardian_name, 'Pat');
  const viewer = async () => (await web('GET', '/api/overview')).remote.children.find((c) => c.username === 'alex').active_session?.guardian_name;
  const reported = !process.env.VESPER_HUB_BIN && !process.env.VESPER_KID_BIN;
  if (reported) await until('the console says who is viewing the laptop', async () => await viewer() === 'Pat');
  kid.ctl('alex', ['remote', 'session-end', '--guardian', 'Pat']);
  if (reported) await until('the console says the view has closed', async () => !await viewer());
  hub.ctl('pat', ['remote', 'disable', 'alex']);
  await web('POST', '/api/kids/leo/remote', { enabled: true });
  await web('POST', '/api/kids/leo/remote', { enabled: false });
  await web('DELETE', `/api/remote/keys/${remote.keys[0].id}`);
  const added = await web('POST', '/api/remote/keys', { label: 'Pat', public_key: key });
  hub.ctl('pat', ['remote', 'key', 'remove', added.id]);
  assert.equal(hub.json('pat', ['remote', 'status']).keys.length, 0);
});

test('Local AI access is granted per child and revoked on the laptop', async () => {
  const publish = { cmd: 'publish_local_ai_host', host: 'gpu-box', dns: 'gpu-box.example.ts.net', key: 'k'.repeat(40), models: [{ recipe: 'qwen-coder', name: 'Qwen Coder', model: 'qwen-coder', port: 8000 }] };
  const { token } = hub.json('pat', ['token', 'create', 'GPU host']);
  const bearer = { Authorization: `Bearer ${token}` };
  const pub = await request('POST', `${HUB_URL}/api/rpc`, { headers: bearer, body: publish });
  assert.equal(pub.json?.type, 'ok', pub.text);
  assert.ok(!(await request('GET', 'http://127.0.0.1:8480/api/overview', { headers: { Cookie: cookie } })).text.includes(publish.key), 'the console never receives the model key');
  hub.ctl('pat', ['ai', 'enable', 'alex', '--harness', 'pi']);
  const grant = (u) => JSON.parse(kid.run(u, ['bash', '-c', `exec 3<>/dev/null; python3 -c 'import socket;s=socket.socket(socket.AF_UNIX);s.connect("/run/vesper/ctl.sock");s.sendall(b"{\\"cmd\\":\\"get_my_local_ai_grant\\"}\\n");print(s.makefile().readline())'`]).out).data.payload;
  await until('grant on laptop', () => grant('alex')?.host === 'gpu-box');
  assert.equal(grant('leo'), null, 'a child without access gets nothing');
  assert.equal(hub.json('pat', ['ai', 'status']).children.find((c) => c.username === 'alex').policy.enabled, true);
  hub.ctl('pat', ['ai', 'disable', 'alex']);
  await until('grant withdrawn', () => !grant('alex')?.host);
  await web('POST', '/api/kids/leo/local-ai', { enabled: true });
  await web('POST', '/api/kids/leo/local-ai', { enabled: false });
  hub.ctl('pat', ['ai', 'clear']);
  assert.equal((await web('GET', '/api/local-ai')).host, null);
  await web('POST', '/api/local-ai/clear');
});

test('a parent checks the laptop for leftover AI keys from the Hub', { skip: process.env.VESPER_HUB_BIN && 'older Hubs have no health check' }, async () => {
  const setAi = async (on) => {
    hub.ctl('pat', ['ai', on ? 'enable' : 'disable', 'alex']);
    await until(`AI access ${on ? 'on' : 'off'} on laptop`, () => kid.json('sam', ['status']).children.find((c) => c.child.username === 'alex').local_ai.enabled === on, 60000);
  };
  const key = 'h'.repeat(40);
  const { token } = hub.json('pat', ['token', 'create', 'Health check GPU host']);
  const pub = await request('POST', `${HUB_URL}/api/rpc`, { headers: { Authorization: `Bearer ${token}` }, body: { cmd: 'publish_local_ai_host', host: 'gpu-box', dns: 'gpu-box.example.ts.net', key, models: [{ recipe: 'qwen-coder', name: 'Qwen Coder', model: 'qwen-coder', port: 8000 }] } });
  assert.equal(pub.json?.type, 'ok', pub.text);

  const [major, minor, patch] = kid.json('sam', ['ping']).version.split('.').map(Number);
  if (major === 0 && (minor < 18 || (minor === 18 && patch <= 3))) {
    // These laptops can't read the job. The Hub must refuse it, and new rules must still arrive.
    hub.refused('pat', ['maint', 'health-check', '--device', laptopId()], /newer Vesper/);
    await setAi(true);
    await setAi(false);
  } else {
    kid.refused('alex', ['maint', 'health-check'], /./);
    const clean = await healthCheck();
    assert.match(clean.summary, /no problems/, clean.log_tail);
    assert.ok(clean.log_tail.includes(HUB_URL), clean.log_tail);

    await setAi(true);
    const remotes = path.join(kid.dir, 'home/alex/.config/omarchy/agent-local/remotes');
    fs.mkdirSync(remotes, { recursive: true });
    fs.writeFileSync(path.join(remotes, 'gpu-box.json'), '{"vesper_managed":true}');
    fs.writeFileSync(path.join(remotes, 'gpu-box.key'), key);
    const allowed = await healthCheck();
    assert.match(allowed.summary, /no problems/, allowed.log_tail);

    await setAi(false);
    const leftover = await healthCheck();
    assert.match(leftover.summary, /1 problem/, leftover.log_tail);
    assert.match(leftover.log_tail, /WARN\] alex: shared AI key still in the home folder for gpu-box/);
    for (const { log_tail } of [allowed, leftover]) assert.ok(!log_tail.includes(key), 'the report never contains the key');
    fs.rmSync(path.join(kid.dir, 'home/alex/.config'), { recursive: true });
  }
  hub.ctl('pat', ['ai', 'clear']);
});

// Stands in for `omarchy-local-ai` on the parent's computer, with its files, output and errors.
const FAKE_ENGINE = `#!/usr/bin/env python3
import json, os, sys
home = os.environ["HOME"]
conf = home + "/.config/omarchy/agent-local"
os.makedirs(conf, exist_ok=True)
has = lambda f: os.path.exists(home + "/" + f)
shares = json.load(open(conf + "/shares.json"))["recipes"] if os.path.exists(conf + "/shares.json") else []
cmd = sys.argv[1:]
open(home + "/engine.log", "a").write(" ".join(cmd) + "\\n")
if cmd == ["share", "--export"]:
    print(json.dumps({"schema": 1, "host": "gpu-box", "dns": "gpu-box.example.ts.net", "key": "k" * 40, "shared": shares}))
elif cmd == ["status", "--json"]:
    print(json.dumps({"last": "qwen-coder", "share_error": "", "models": {"qwen-coder": {"kind": "text", "name": "Qwen Coder", "unit": "active" if has("running") else "inactive"}}}))
elif cmd[0] == "share":
    if not has("operator"): sys.exit("Error: Let this user change Tailscale Serve: sudo tailscale set --operator=$USER")
    json.dump({"recipes": [cmd[1]]}, open(conf + "/shares.json", "w"))
elif cmd[0] == "start":
    if has("busy"): sys.exit("Error: Not enough free memory")
    open(home + "/running", "w")
`;
// Answers for the shared model with the HTTP status in /etc/model-answer, or not at all.
const FAKE_CURL = `#!/bin/bash
case "\${@: -1}" in */local-ai/*) ;; *) exec /usr/bin/curl "$@" ;; esac
while [ "$1" != -D ]; do shift; done
[ -s /etc/model-answer ] || exit 28
printf 'HTTP/1.1 %s X\\r\\n\\r\\n' "$(cat /etc/model-answer)" > "$2"
`;

test("turning a child on shares the parent computer's model, and the console says what each laptop found", { skip: (process.env.VESPER_HUB_BIN || process.env.VESPER_KID_BIN) && 'older versions have no Local AI switch' }, async () => {
  fs.writeFileSync(path.join(hub.dir, 'bin/omarchy-local-ai'), FAKE_ENGINE, { mode: 0o755 });
  fs.writeFileSync(path.join(hub.dir, 'bin/tailscale'), '#!/bin/sh\n[ "$1" = ip ] && echo 100.64.0.7\n', { mode: 0o755 });
  fs.writeFileSync(path.join(kid.dir, 'bin/curl'), FAKE_CURL, { mode: 0o755 });
  const home = path.join(hub.dir, 'home/pat');
  const touch = (f) => { fs.writeFileSync(path.join(home, f), ''); fs.chownSync(path.join(home, f), 3000, 3000); };
  const drop = (f) => fs.rmSync(path.join(home, f), { force: true });
  const starts = () => fs.readFileSync(path.join(home, 'engine.log'), 'utf8').split('\n').filter((l) => l.startsWith('start')).length;
  const host = () => JSON.parse(hub.ctl('pat', ['--json', 'ai', 'host'], { env: { XDG_RUNTIME_DIR: '/home/pat' } })).outcome;
  const nothing = { hosting: false, problem: null, needs_operator: false };
  const wanted = (m, u) => m.json(u, ['--local', 'status']).local_ai_wanted;
  const alexRow = async () => (await web('GET', '/api/local-ai')).children.find((c) => c.username === 'alex');
  const found = (result) => until(`laptop to report ${result}`, async () => (await alexRow()).laptops[0]?.check.result === result);
  const report = async () => (await web('GET', '/api/local-ai')).host_report;

  assert.deepEqual(host(), nothing, 'nothing is shared before a parent asks');
  assert.equal(wanted(hub, 'pat'), false);
  kid.refused('alex', ['--local', 'ai', 'enable', 'alex'], /admin|forbidden/i);

  await web('POST', '/api/kids/alex/local-ai', { enabled: true });
  assert.equal(wanted(hub, 'pat'), true);
  assert.equal(host().needs_operator, true, 'Tailscale wants an administrator once');
  assert.match((await report()).problem, /password once/);
  assert.equal((await web('GET', '/api/local-ai')).host, null);

  touch('operator');
  assert.deepEqual(host(), { hosting: true, problem: null, needs_operator: false });
  assert.equal(starts(), 1);
  assert.deepEqual(await report(), { host: 'gpu-box', tailscale_ip: '100.64.0.7', problem: null });
  await found('no_tailscale');
  assert.equal(wanted(kid, 'sam'), false, "a laptop's own daemon never asks for a host");

  // Each of these is a new problem, checked again when the parent's computer publishes a change.
  const answers = (code) => fs.writeFileSync(path.join(kid.dir, 'etc/model-answer'), code);
  const republish = () => { fs.existsSync(path.join(home, 'running')) ? drop('running') : touch('running'); host(); };
  fs.writeFileSync(path.join(kid.dir, 'bin/tailscale'), '#!/bin/sh\n[ "$1" = ip ] && echo 100.64.0.9\n', { mode: 0o755 });
  republish();
  await found('unreachable');
  assert.equal((await alexRow()).laptops[0].check.tailscale_ip, '100.64.0.9');
  answers('502'); republish(); await found('model_off');
  answers('200'); republish(); await found('ok');
  assert.equal((await alexRow()).laptops[0].device_name, 'kid-pc');
  assert.equal(starts(), 1, 'a model the parent stops stays stopped until the next sign-in');

  // The next sign-in starts it again; a start that fails says why and is not repeated.
  drop('vesper-local-ai-started'); drop('running'); touch('busy');
  assert.match(host().problem, /Not enough free memory/);
  assert.match(host().problem, /Not enough free memory/);
  assert.equal(starts(), 2);
  drop('busy'); drop('vesper-local-ai-started');
  assert.equal(host().problem, null);
  assert.equal(starts(), 3);

  await web('POST', '/api/local-ai/clear');
  assert.equal(wanted(hub, 'pat'), false, 'stopping turns every child off, so the tray does not share it again');
  assert.deepEqual(host(), nothing);
  await until('laptop check withdrawn', async () => (await alexRow()).laptops.length === 0);
  for (const [m, b] of [[hub, 'omarchy-local-ai'], [hub, 'tailscale'], [kid, 'curl'], [kid, 'tailscale']]) fs.rmSync(path.join(m.dir, 'bin', b));
});

// --- Other parent computers, backups and moving house -------------------------------------------

test("a parent's own computer signs in to the Hub, runs commands there and signs out", async () => {
  const { token, record } = hub.json('pat', ['token', 'create', 'Parent Laptop']);
  assert.ok(!hub.ctl('pat', ['token', 'list']).includes(token), 'listing tokens never shows the secret');
  kid.refused('sam', ['login', HUB_URL], /.+/, { input: 'not-a-token\n' });
  kid.ctl('sam', ['login', HUB_URL], { input: `${token}\n` });
  const saved = path.join(kid.dir, 'home/sam/.config/vesper/client.json');
  assert.equal(fs.statSync(saved).mode & 0o777, 0o600);
  assert.equal(kid.json('sam', ['sync', 'status']).role, 'hub', 'commands now go to the Hub');
  assert.equal(kid.json('sam', ['--local', 'sync', 'status']).role, 'spoke');
  kid.ctl('sam', ['doctor']);
  assert.ok(kid.ctl('sam', ['console-url']).startsWith(HUB_URL));
  hub.ctl('pat', ['token', 'revoke', record.id]);
  kid.refused('sam', ['status'], /token|revoked|sign/i);
  kid.ctl('sam', ['logout']);
  assert.equal(kid.json('sam', ['sync', 'status']).role, 'spoke');
  const made = await web('POST', '/api/tokens', { label: 'Phone' });
  await web('DELETE', `/api/tokens/${made.record.id}`);
  assert.ok(!(await web('GET', '/api/tokens')).tokens.some((t) => t.id === made.record.id));
});

test("a parent's own computer signs in without a token once a parent allows the code it shows", { skip: (process.env.VESPER_HUB_BIN || process.env.VESPER_KID_BIN) && 'older versions ask for a token' }, async () => {
  // `vesperctl login` as someone types it in a terminal.
  const login = (user) => {
    const [bin, args] = kid.wrap(user, ['script', '-qec', `vesperctl login ${HUB_URL}`, '/dev/null']);
    const run = { out: '' };
    const child = spawn(bin, args, { stdio: ['pipe', 'pipe', 'inherit'] });
    child.stdout.on('data', (d) => { run.out += d; });
    run.exited = new Promise((r) => child.once('exit', r));
    return run;
  };
  const waiting = async () => (await web('GET', '/api/overview')).sign_ins;
  const tokens = async () => (await web('GET', '/api/tokens')).tokens;
  const before = (await tokens()).length;

  const child = login('alex');
  assert.notEqual(await child.exited, 0);
  assert.match(child.out, /child's account/);
  assert.deepEqual(await waiting(), []);

  const sam = login('sam');
  const [asked] = await until('sign-in request', async () => { const w = await waiting(); return w.length && w; });
  await until('code on the computer', () => /\d{3} \d{3}/.test(sam.out));
  assert.equal(sam.out.match(/(\d{3}) (\d{3})/).slice(1).join(''), asked.code, 'both screens show the same code');
  assert.equal(asked.computer, 'kid-pc (sam)');
  const anonymous = await request('POST', `${HUB_URL}/api/sign-ins/${asked.request_id}`, { body: { approve: true } });
  assert.equal(anonymous.status, 401, 'only a signed-in parent can allow it');
  assert.equal((await tokens()).length, before, 'nothing is granted before that');
  await web('POST', `/api/sign-ins/${asked.request_id}`, { approve: true });
  assert.equal(await sam.exited, 0, sam.out);
  assert.equal(kid.json('sam', ['sync', 'status']).role, 'hub');

  // It remembers the Hub's key: a different one is refused, and a sign-in from before that learns it.
  const saved = path.join(kid.dir, 'home/sam/.config/vesper/client.json');
  const config = JSON.parse(fs.readFileSync(saved, 'utf8'));
  const write = (c) => fs.writeFileSync(saved, JSON.stringify(c));
  assert.match(config.hub_key, /^sha256\/\//);
  write({ ...config, hub_key: `sha256//${'A'.repeat(43)}=` });
  kid.refused('sam', ['status'], /key is not the one/);
  write({ hub_url: config.hub_url, token: config.token });
  kid.run('sam', ['timeout', '3', 'vesperctl', 'watch']);
  assert.equal(JSON.parse(fs.readFileSync(saved, 'utf8')).hub_key, config.hub_key);

  const mine = (await tokens()).find((t) => t.label === 'kid-pc (sam)');
  await web('DELETE', `/api/tokens/${mine.id}`);
  kid.refused('sam', ['status'], /token|revoked|sign/i);
  kid.ctl('sam', ['logout']);

  const refused = login('sam');
  const [again] = await until('second request', async () => { const w = await waiting(); return w.length && w; });
  await web('POST', `/api/sign-ins/${again.request_id}`, { approve: false });
  assert.notEqual(await refused.exited, 0);
  assert.match(refused.out, /a parent refused/);
  assert.equal((await tokens()).length, before);
  assert.ok(!fs.existsSync(saved));
});

test('a new computer in a home with a Hub asks what it is, and makes a second Hub only when told to', { skip: (process.env.VESPER_HUB_BIN || process.env.VESPER_KID_BIN) && 'older versions do not ask' }, async () => {
  const pc = new Machine('new-pc', [['sam', 3000, true], ['alex', 3001]], defaultBin, ['--no-local-web'], '192.168.77.9');
  movers.push(pc);
  fs.writeFileSync(path.join(pc.dir, 'bin/sudo'), '#!/bin/sh\necho "$@" >> /tmp/sudo.log\n', { mode: 0o755 });
  await pc.start();
  // As typed in a terminal. `script` ends with the command's own exit code.
  const type = (user, args, input) => {
    const [bin, argv] = pc.wrap(user, ['script', '-qefc', `vesperctl ${args}`, '/dev/null']);
    const run = { out: '' };
    const p = spawn(bin, argv, { stdio: ['pipe', 'pipe', 'inherit'] });
    p.stdout.on('data', (d) => { run.out += d; });
    p.stdin.write(input);
    run.exited = new Promise((r) => p.once('exit', r));
    return run;
  };
  const answers = async (args, input, pattern, code = 0) => {
    const run = type('sam', args, input);
    assert.equal(await run.exited, code, run.out);
    assert.match(run.out, pattern);
  };
  const setup = () => pc.json('sam', ['--local', 'setup', 'status']);

  await web('POST', '/api/setup/lan', { enabled: false });
  const none = pc.run('sam', ['vesperctl', 'setup', 'start']);
  assert.equal(none.code, 3, 'without a Hub the installer goes on as before');
  assert.doesNotMatch(none.out, /already has/);
  await web('POST', '/api/setup/lan', { enabled: true });

  await until('the tray and console to know the Hub', () => setup().pair_code.discovered_hubs.some((h) => h.startsWith('hub ')));
  assert.equal(setup().pair_code.searching, false);
  const unattended = pc.run('sam', ['vesperctl', 'setup', 'start']);
  assert.equal(unattended.code, 0);
  assert.match(unattended.out, /already has a Vesper Hub: hub\.[\s\S]*vesperctl setup parent/);
  await answers('setup start', '\n', /Nothing was changed/);
  await answers('setup start', '9\n3\n', /isn't a number from 1 to 3[\s\S]*sudo vesperctl setup hub/);
  await answers('setup start', '3\n', /sudo vesperctl setup hub[\s\S]*hub import/);
  await answers('setup claim-owner', '\n', /already has a Vesper Hub: hub\.[\s\S]*Nothing was changed/);
  pc.refused('root', ['setup', 'parent', HUB_URL], /without sudo/, { env: { SUDO_USER: 'root' } });
  const log = path.join('/proc', String(pc.pid), 'root/tmp/sudo.log');
  fs.rmSync(log, { force: true });
  pc.ctl('root', ['setup', 'parent', HUB_URL], { env: { SUDO_USER: 'sam' } });
  assert.equal(fs.readFileSync(log, 'utf8'), `-H -u sam -- vesperctl login -- ${HUB_URL}\nsystemctl disable --now vesperd.service\n`);
  assert.equal(setup().owner, null);
  assert.equal(setup().pair_code.eligible, true);

  const waiting = async () => (await web('GET', '/api/overview')).sign_ins;
  const parent = async (approve) => {
    const run = type('sam', 'setup start', '1\n');
    const [asked] = await until('sign-in request', async () => { const w = await waiting(); return w.length && w; });
    assert.equal(asked.computer, 'new-pc (sam)');
    await until('its code', () => /\d{3} \d{3}/.test(run.out));
    await web('POST', `/api/sign-ins/${asked.request_id}`, { approve });
    run.code = await run.exited;
    return run;
  };
  fs.rmSync(log, { force: true });
  const allowed = await parent(true);
  assert.equal(allowed.code, 0, allowed.out);
  assert.equal(fs.readFileSync(log, 'utf8'), 'systemctl disable --now vesperd.service\n');
  fs.rmSync(log);
  assert.equal(pc.json('sam', ['setup', 'status']).owner.display_name, 'Pat', "commands go to the family's Hub");
  assert.equal(setup().owner, null);
  const token = (await web('GET', '/api/tokens')).tokens.find((t) => t.label === 'new-pc (sam)');
  await web('DELETE', `/api/tokens/${token.id}`);
  pc.ctl('sam', ['logout']);
  const refused = await parent(false);
  assert.notEqual(refused.code, 0);
  assert.ok(!fs.existsSync(log), 'a refused computer keeps its service');

  // A child's computer shows the code of the latest claim in the terminal, until the Hub has it.
  const child = type('sam', 'setup start', '2\n');
  const dev = await until('new-pc to appear', async () => (await web('GET', '/api/pair/unclaimed')).devices.find((d) => d.hostname === 'new-pc'));
  const claim = async (n) => {
    await web('POST', '/api/pair/challenge', { device_id: dev.device_id, kids: ['alex'], prefer_lan: true });
    return until(`code ${n}`, () => [...child.out.matchAll(/Type this code in Vesper: (\d{3}-\d{3})/g)][n - 1]?.[1]);
  };
  await claim(1);
  const code = await claim(2);
  await until('approval', () => hub.run('pat', ['vesperctl', 'sync', 'approve', dev.device_id, code, '--kid', 'alex', '--lan']).code === 0);
  assert.equal(await child.exited, 0, child.out);
  assert.match(child.out, /connected to your Hub/);
  pc.ctl('sam', ['setup', 'unpair']);
  hub.ctl('pat', ['sync', 'remove', dev.device_id]);

  await answers('setup claim-owner', '1\n', /second Hub anyway/);
  assert.equal(setup().owner.username, 'sam');
  assert.equal(pc.run('sam', ['vesperctl', 'setup', 'start']).code, 3, 'a computer that is set up is not asked');
  await pc.stop();
});

test('settings back up to a file without secrets and restore', async () => {
  hub.ctl('pat', ['backup', 'export', '--output', '/home/pat/backup.json']);
  const raw = fs.readFileSync(path.join(hub.dir, 'home/pat/backup.json'), 'utf8');
  assert.doesNotMatch(raw, /argon2|sync_token/);
  assert.deepEqual(JSON.parse(raw).children.map((c) => c.username).sort(), ['alex', 'leo']);
  hub.ctl('pat', ['schedule', 'set', 'alex', '--weekday', '5']);
  hub.ctl('pat', ['backup', 'import', '/home/pat/backup.json']);
  assert.equal(hub.json('pat', ['schedule', 'show', 'alex']).schedules[0].daily_limit_mins, 120);
  await web('POST', '/api/backup/import', JSON.parse(await web('GET', '/api/backup/export').then((b) => (typeof b === 'string' ? b : JSON.stringify(b)))));
  await web('PUT', '/api/settings/rewards', { presets: [{ label: 'Reading', minutes: 20 }] });
  assert.equal(hub.json('pat', ['setup', 'status']).reward_presets[0].label, 'Reading');
});

test('exporting or restoring the Hub from another computer needs the Parent PIN', { skip: process.env.VESPER_HUB_BIN && 'older Hubs export without it' }, async () => {
  fs.writeFileSync(path.join(hub.dir, 'home/pat/pass'), 'correct horse battery\n');
  const { token } = await web('POST', '/api/tokens', { label: 'Desk PC' });
  const cmd = ['--hub', 'http://127.0.0.1:8480', '--token', token, 'hub', 'export', '/home/pat/remote.vesper', '--passphrase-file', '/home/pat/pass'];
  hub.refused('pat', cmd, /PIN/);
  hub.refused('pat', cmd, /Incorrect Parent PIN/, { input: '000000\n' });
  assert.ok(!fs.existsSync(path.join(hub.dir, 'home/pat/remote.vesper')));
  hub.ctl('pat', cmd, { input: `${PIN}\n` });
  assert.ok(fs.existsSync(path.join(hub.dir, 'home/pat/remote.vesper')));
  // Restoring over it asks for the PIN too.
  const restore = cmd.map((a) => (a === 'export' ? 'import' : a));
  hub.refused('pat', restore, /PIN/);
  hub.refused('pat', restore, /Incorrect Parent PIN/, { input: '000000\n' });
  hub.ctl('pat', restore, { input: `${PIN}\n` });
  await signIn();
});

test('changing the PIN or the owner from another computer needs the Parent PIN', { skip: process.env.VESPER_HUB_BIN && 'older Hubs change them without it' }, async () => {
  const { token } = await web('POST', '/api/tokens', { label: 'Den PC' });
  const remote = ['--hub', 'http://127.0.0.1:8480', '--token', token];
  hub.refused('pat', [...remote, 'pin', 'set'], /PIN/, { input: '246802\n' });
  hub.refused('pat', [...remote, 'pin', 'set'], /Incorrect Parent PIN/, { input: '246802\n000000\n' });
  const claim = (login) => [...remote, 'setup', 'claim-owner', '--tailscale-login', login];
  hub.refused('pat', claim('robin@example.com'), /Incorrect Parent PIN/, { input: '000000\n' });
  assert.equal(hub.json('pat', ['setup', 'status']).owner.tailscale_login, OWNER);
  hub.ctl('pat', claim('robin@example.com'), { input: `${PIN}\n` });
  hub.ctl('pat', claim(OWNER), { input: `${PIN}\n` });
  hub.ctl('pat', [...remote, 'pin', 'set'], { input: `246802\n${PIN}\n` });
  // An administrator on the Hub needs no PIN, so a forgotten one is replaced there.
  hub.ctl('pat', ['pin', 'set'], { input: `${PIN}\n` });
  await signIn();
});

test('the whole Hub exports to an encrypted file that needs its passphrase', async () => {
  const env = { VESPER_HUB_PASSPHRASE: 'correct horse battery' };
  fs.writeFileSync(path.join(hub.dir, 'home/pat/pass'), 'correct horse battery\n');
  fs.writeFileSync(path.join(hub.dir, 'home/pat/wrong'), 'wrong passphrase here\n');
  hub.ctl('pat', ['hub', 'export', '/home/pat/hub.vesper', '--passphrase-file', '/home/pat/pass'], { env });
  assert.ok(!fs.readFileSync(path.join(hub.dir, 'home/pat/hub.vesper')).includes('SQLite format'), 'the archive is encrypted');
  // Typed by a person, a new passphrase has to be the same twice. From a script it is read once. Older Hubs ask once.
  if (!process.env.VESPER_HUB_BIN) {
    const typed = (command, input) => hub.run('pat', ['script', '-qefc', `vesperctl hub ${command}`, '/dev/null'], { input });
    const differs = typed('export /home/pat/typed.vesper', 'four blue kitez\nfour blue kites\n');
    assert.notEqual(differs.code, 0);
    assert.match(differs.out, /passphrases are different, so no backup was made/);
    assert.ok(!fs.existsSync(path.join(hub.dir, 'home/pat/typed.vesper')));
    const same = typed('export /home/pat/typed.vesper', 'four blue kites\nfour blue kites\n');
    assert.equal(same.code, 0, same.out);
    hub.ctl('pat', ['hub', 'export', '/home/pat/piped.vesper'], { input: 'four blue kites\n' });
    for (const file of ['typed', 'piped']) {
      const restored = typed(`import /home/pat/${file}.vesper`, 'four blue kites\n');
      assert.equal(restored.code, 0, restored.out);
    }
    await signIn();
  }
  hub.ctl('pat', ['pause', '--minutes', '5']);
  hub.refused('pat', ['hub', 'import', '/home/pat/hub.vesper', '--passphrase-file', '/home/pat/wrong'], /passphrase|decrypt|corrupt/i);
  hub.ctl('pat', ['hub', 'import', '/home/pat/hub.vesper', '--passphrase-file', '/home/pat/pass']);
  assert.equal(hub.json('pat', ['status']).children.every((c) => c.access.allowed), true, 'import restored the state from before the pause');
  assert.equal((await request('GET', 'http://127.0.0.1:8480/api/overview', { headers: { Cookie: cookie } })).status, 401, 'importing a Hub signs every browser out');
  await signIn();
});

test('the Hub warns about a child with an administrator account on it, and changes nothing', { skip: process.env.VESPER_HUB_BIN && 'older Hubs have no warning' }, async () => {
  const etc = (f) => path.join(hub.dir, 'etc', f);
  const before = ['passwd', 'group'].map((f) => fs.readFileSync(etc(f), 'utf8'));
  const checks = () => JSON.parse(hub.run('pat', ['vesperctl', '--json', 'doctor']).out).checks.filter((c) => c.name.startsWith('child_isolation:') && !c.ok).map((c) => c.name);
  const seen = async () => (await web('GET', '/api/overview')).children.filter((c) => c.hub_admin).map((c) => c.status.child.username);
  fs.appendFileSync(etc('passwd'), 'alex:x:3001:3001::/home/alex:/bin/bash\nleo:x:3002:3002::/home/leo:/bin/bash\n');
  try {
    assert.deepEqual([checks(), await seen()], [[], []], 'an ordinary account is fine');
    for (const group of ['wheel', 'sudo']) {
      const groups = before[1].split('\n').filter((l) => !l.startsWith(`${group}:`)).join('\n') + `${group}:x:27:pat,alex\n`;
      fs.writeFileSync(etc('group'), groups);
      assert.deepEqual([checks(), await seen()], [['child_isolation:alex'], ['alex']], group);
      assert.equal(fs.readFileSync(etc('group'), 'utf8'), groups);
    }
  } finally {
    ['passwd', 'group'].forEach((f, i) => fs.writeFileSync(etc(f), before[i]));
  }
  assert.deepEqual(await seen(), []);
});

test('a child who can become root without an administrator account is reported, and one with only the theme rules is not', { skip: (process.env.VESPER_HUB_BIN || process.env.VESPER_KID_BIN) && 'older versions have no such check' }, async () => {
  const etc = (m, f) => path.join(m.dir, 'etc', f);
  const hex = '[0-9a-f]'.repeat(6);
  const browser = '/usr/bin/omarchy-theme-set-browser-policy';
  const theme = `alex ALL=(root) NOPASSWD: ${browser} ${hex}\n`;
  const doctor = (m, user) => JSON.parse(m.run(user, ['vesperctl', '--local', '--json', 'doctor']).out).checks.find((c) => c.name === 'child_isolation:alex');
  const onHub = async () => (await overviewKid('alex')).hub_root_access;
  const saved = ['passwd', 'group'].map((f) => fs.readFileSync(etc(hub, f), 'utf8'));
  fs.appendFileSync(etc(hub, 'passwd'), 'alex:x:3001:3001::/home/alex:/bin/bash\n');
  try {
    for (const [m, parent] of [[kid, 'sam'], [hub, 'pat']]) {
      const rules = etc(m, 'sudoers.d/99_test');
      const groups = fs.readFileSync(etc(m, 'group'), 'utf8');
      const setRules = (text) => fs.writeFileSync(rules, text, { mode: 0o440 });
      const expect = async (ok, pattern, result) => {
        const d = doctor(m, parent);
        assert.equal(d.ok, ok, d.detail);
        assert.match(d.detail, pattern);
        if (m === hub) assert.equal((await onHub()).result, result);
      };
      await expect(true, /isolated/, 'none');

      fs.writeFileSync(etc(m, 'group'), `${groups}docker:x:970:alex\n`);
      await expect(false, /through the group docker/, 'found');
      if (m === kid) assert.match((await healthCheck()).log_tail, /WARN\] alex: can still become an administrator, through the group docker/);
      fs.writeFileSync(etc(m, 'group'), groups);

      setRules('alex ALL=(ALL) NOPASSWD: ALL\n');
      await expect(false, /through the sudo rule \(ALL\) NOPASSWD: ALL/, 'found');

      // The rule that lets a child change Omarchy's theme is fine only while nobody but root can change its script.
      const root = (cmd) => assert.equal(m.run('root', ['sh', '-ec', cmd]).code, 0, cmd);
      root(`mkdir -m 755 /run/up /run/work; mount -t overlay -o lowerdir=/usr/bin,upperdir=/run/up,workdir=/run/work theme /usr/bin; printf '#!/bin/sh\\n' > ${browser}; chmod 755 ${browser}`);
      try {
        setRules(theme);
        await expect(true, /isolated/, 'none');
        root(`chown 3001 ${browser}`);
        await expect(false, /through the sudo rule .*browser-policy/, 'found');
      } finally {
        root('umount -l /usr/bin');
      }
      fs.rmSync(rules);

      const sudo = path.join(m.dir, 'bin/sudo');
      fs.writeFileSync(sudo, '#!/bin/sh\nexit 127\n', { mode: 0o755 });
      await expect(false, /couldn't check whether alex/, 'unknown');
      fs.rmSync(sudo);
      await expect(true, /isolated/, 'none');
    }
  } finally {
    ['passwd', 'group'].forEach((f, i) => fs.writeFileSync(etc(hub, f), saved[i]));
  }
  assert.equal(await onHub(), null, 'no account on the Hub, so nothing to say');
});

test('a child is refused at sign-in only while they should be, and removing the login gate or Vesper refuses nobody', async () => {
  const pam = path.join(kid.dir, 'etc/pam.d/common-account');
  const original = fs.readFileSync(pam, 'utf8');
  const everyone = () => Object.fromEntries(['root', 'sam', 'alex', 'leo'].map((u) => [u, kid.pamLogin(u) === 0]));
  const open = { root: true, sam: true, alex: true, leo: true };
  const settles = (what, expected) => until(what, () => JSON.stringify(everyone()) === JSON.stringify(expected));
  const gate = (...args) => kid.ctl('root', ['--local', 'setup', 'pam', ...args]);
  // The laptop may still hold the pause that the test above undid on the Hub.
  await until('both kids allowed on the laptop', () => kidStatus('alex').access.allowed && kidStatus('leo').access.allowed);
  assert.deepEqual(everyone(), open, 'before the gate');

  // Turned on by hand, it refuses every locked child, whatever the reason.
  gate('--enable');
  assert.equal(kid.json('sam', ['--local', 'setup', 'status']).pam.installed, true);
  assert.deepEqual(everyone(), open, 'the gate lets everyone in while nobody is locked');
  hub.ctl('pat', ['lock', 'alex', '--minutes', '30']);
  await settles('only alex refused', { ...open, alex: false });
  hub.ctl('pat', ['unlock', 'alex']);
  await settles('alex allowed again', open);
  gate('--disable');
  assert.equal(fs.readFileSync(pam, 'utf8'), original);
  if (process.env.VESPER_HUB_BIN || process.env.VESPER_KID_BIN) return; // older versions have no switch

  // Turned on by a child's switch, it refuses that child, and only at bedtime. The laptop is a dry run
  // here, so the test makes the change to the login files that vesperd would start. Alex still has extra
  // time from an earlier test, so this uses Leo.
  fs.rmSync(path.join(kid.dir, 'etc/vesper/login-gate'));
  gate('--enable', '--for-switch');
  const before = (await web('GET', '/api/overview')).children.find((c) => c.status.child.username === 'leo').schedules;
  await web('PUT', '/api/kids/leo/bedtime-no-login', { enabled: true });
  hub.ctl('pat', ['lock', 'leo', '--minutes', '30']);
  await until('lock on laptop', () => !kidStatus('leo').access.allowed);
  await sleep(2500);
  assert.deepEqual(everyone(), open, 'a lock is not bedtime');
  hub.ctl('pat', ['unlock', 'leo']);
  const bedtime = [{ day_mask: 127, daily_limit_mins: null, allowed_windows: [{ start: '00:00:00', end: '00:01:00' }] }];
  for (const u of ['alex', 'leo']) await web('PUT', `/api/kids/${u}/schedule`, { schedules: bedtime });
  await settles('Leo refused at bedtime', { ...open, leo: false });
  await kid.stop();
  assert.deepEqual(everyone(), open, 'without vesperd everyone gets in');
  await kid.start();
  await settles('refused again', { ...open, leo: false });
  await web('PUT', '/api/kids/leo/bedtime-no-login', { enabled: false });
  await settles('the switch is off', open);
  for (const u of ['alex', 'leo']) await web('PUT', `/api/kids/${u}/schedule`, { schedules: before });
  await until('both kids allowed again', () => kidStatus('alex').access.allowed && kidStatus('leo').access.allowed);

  // Updating takes out the gate from before the switch before its program is replaced, and vesperd puts the
  // new one in. Removing the Arch package removes either.
  const old = original.replace(/^account/m, 'account required pam_exec.so quiet stdout /usr/local/bin/vesper-pam-check # vesper-pam-gate\naccount');
  const script = (step) => { const r = kid.run('root', ['bash', '-c', `. /var/lib/src/packaging/vesper.install && ${step}`]); assert.equal(r.code, 0, r.err); };
  fs.writeFileSync(pam, old);
  script('pre_upgrade');
  assert.equal(fs.readFileSync(pam, 'utf8'), original);
  gate('--enable', '--for-switch');
  assert.equal(fs.readFileSync(path.join(kid.dir, 'etc/vesper/login-gate'), 'utf8'), 'old\n', 'it keeps refusing every locked child');
  for (const text of [fs.readFileSync(pam, 'utf8'), old]) {
    fs.writeFileSync(pam, text);
    script('pre_remove');
    assert.equal(fs.readFileSync(pam, 'utf8'), original);
  }
});

test('laptops can be pointed at a new Hub address, and tokens rotated', async () => {
  hub.ctl('pat', ['sync', 'migrate-spokes', 'https://new-hub.example.ts.net:8443']);
  await web('POST', '/api/sync/redirect', { new_hub_url: null });
  assert.equal(hub.json('pat', ['sync', 'status']).redirect_hub_url ?? null, null);
  kid.ctl('sam', ['setup', 'set-hub', 'http://127.0.0.1:8480']);
  hub.ctl('pat', ['lock', 'alex', '--minutes', '2']);
  await until('sync at the new address', () => !kidStatus().access.allowed);
  hub.ctl('pat', ['unlock', 'alex']);
  await until('unlock on laptop', () => kidStatus().access.allowed);
  assert.match(hub.ctl('pat', ['setup', 'pair-spoke', '--name', 'den-pc', '--kid', 'leo', '--lan']), new RegExp(`--spoke --hub '${HUB_URL}' .*--kid 'leo'`));
  assert.ok((await web('POST', '/api/sync/pairing')).sync_token);
});

// --- Restarts and upgrades ----------------------------------------------------------------------

test('the laptop keeps enforcing with the Hub off, and everything survives a restart or upgrade', async () => {
  const facts = async () => ({
    schedule: hub.json('pat', ['schedule', 'show', 'alex']).schedules,
    apps: hub.json('pat', ['app', 'list', 'alex']).rules,
    web: hub.json('pat', ['web', 'show', 'alex']).policy,
    sites: (await web('GET', '/api/kids/alex/web-rules')).rules,
    bank: (await overviewKid('alex')).status.time_bank_mins,
    owner: hub.json('pat', ['setup', 'status']).owner,
    devices: hub.json('pat', ['sync', 'status']).devices.map((d) => d.device_id),
  });
  const before = await facts();
  const { entries: [lastAudit] } = hub.json('pat', ['audit', '--limit', '1']);
  hub.ctl('pat', ['lock', 'leo', '--minutes', '60']);
  await until('lock on laptop', () => !kidStatus('leo').access.allowed);
  const phoneCanApprove = () => kid.json('leo', ['--local', 'status']).phone_can_approve;
  if (!process.env.VESPER_KID_BIN) assert.equal(phoneCanApprove(), true);
  await hub.stop();
  await kid.stop();
  if (process.env.VESPER_UPGRADE_BIN) for (const m of [hub, kid]) m.install(process.env.VESPER_UPGRADE_BIN);
  await kid.start();
  assert.equal(kidStatus('leo').access.allowed, false, 'still locked while the Hub is off');
  assert.equal(kid.login('leo').code, 1);
  if (!process.env.VESPER_KID_BIN) await until('the laptop to notice that no phone can approve', () => phoneCanApprove() === false);
  kid.ctl('leo', ['pin', 'unlock', '--minutes', '15'], { input: `${PIN}\n` });
  await hub.start();
  await signIn();
  assert.deepEqual(await facts(), before);
  assert.ok(hub.json('pat', ['audit', '--limit', '500']).entries.some((e) => e.id === lastAudit.id && e.action === lastAudit.action), 'the audit log is kept');
  await until('offline PIN unlock reaches the Hub', async () => (await overviewKid('leo')).status.access.allowed);
  if (!process.env.VESPER_KID_BIN) await until('the laptop to notice the Hub is back', phoneCanApprove);
  // A laptop paired by code gets its own key; one paired on an older Hub moves to its own after the upgrade.
  if (!process.env.VESPER_HUB_BIN || process.env.VESPER_UPGRADE_BIN) {
    await until('the laptop syncs with its own key', () => hub.json('pat', ['sync', 'status']).devices.every((d) => d.own_key));
  }
});

test('a backup restored on two Hubs: the second asks the parent, then its laptop follows without pairing', { skip: (process.env.VESPER_HUB_BIN || process.env.VESPER_KID_BIN) && 'older versions do not know which Hub is in charge' }, async () => {
  const file = ['/home/pat/twice.vesper', '--passphrase-file', '/home/pat/pass'];
  const pauseReaches = async () => {
    hub.ctl('pat', ['lock', 'alex', '--minutes', '30']);
    await until('pause on the laptop', () => !kidStatus().access.allowed);
    hub.ctl('pat', ['unlock', 'alex']);
    await until('unpause on the laptop', () => kidStatus().access.allowed);
  };
  hub.ctl('pat', ['hub', 'export', ...file]);
  hub.ctl('pat', ['hub', 'import', ...file]);
  await pauseReaches();
  hub.ctl('pat', ['lock', 'alex', '--minutes', '30']);
  await until('pause on the laptop', () => !kidStatus().access.allowed);

  // The same backup on an empty computer at the same address, which knows nothing of the first copy.
  await hub.stop();
  fs.rmSync(path.join(hub.dir, 'lib/vesper'), { recursive: true });
  await hub.start();
  hub.ctl('pat', ['setup', 'claim-owner', '--display-name', 'Pat']);
  hub.ctl('pat', ['pin', 'set'], { input: `${PIN}\n` });
  hub.ctl('pat', ['hub', 'import', ...file]);
  await signIn();
  assert.ok((await web('GET', '/api/overview')).restored_at, 'a parent has to check which devices the backup allows');
  const other = await until('the Hub to hear of the first copy', async () => (await web('GET', '/api/overview')).replaced_by);
  assert.equal(other.device, hub.json('pat', ['sync', 'status']).devices[0].device_name);
  hub.refused('pat', ['unlock', 'alex'], /Another copy of this Hub/);
  const refused = await request('PUT', 'http://127.0.0.1:8480/api/settings/notifications', { body: {}, headers: { Cookie: cookie } });
  assert.equal(refused.status, 409);
  await sleep(2500);
  assert.equal(kidStatus().access.allowed, false, 'the laptop keeps the limits it had');

  const use = (pin) => request('POST', 'http://127.0.0.1:8480/api/hub/use', { body: { pin }, headers: { Cookie: cookie } });
  assert.equal((await use('000000')).status, 401);
  await web('POST', '/api/hub/use', { pin: PIN });
  await until('the laptop follows this Hub', () => kidStatus().access.allowed);
  await web('POST', '/api/hub/devices-checked', {});
  assert.equal((await web('GET', '/api/overview')).restored_at, null);
  await pauseReaches();
});

test('removing a child or a laptop takes effect', async () => {
  hub.ctl('pat', ['kid', 'add', 'mia', '--display-name', 'Mia', '--uid', '3009']);
  assert.match(hub.ctl('pat', ['status']), /Mia/);
  await web('DELETE', '/api/kids/mia');
  hub.ctl('pat', ['kid', 'remove', 'leo']);
  await until('child gone from laptop', () => kid.json('sam', ['kid', 'list']).children.length === 1);
  assert.equal(kid.login('leo').code, 0, 'an unmanaged account is never blocked');
  const { devices } = hub.json('pat', ['sync', 'status']);
  hub.ctl('pat', ['sync', 'rotate-token']);

  // The installers end with `setup start`. Only a laptop that its Hub says was removed is freed by it.
  const newer = !process.env.VESPER_HUB_BIN && !process.env.VESPER_KID_BIN;
  const installAgain = async (user = 'sam') => {
    await kid.stop();
    await kid.start();
    return kid.run(user, ['vesperctl', 'setup', 'start']);
  };
  const paired = () => kid.json('sam', ['sync', 'status']).role === 'spoke' && kid.json('sam', ['kid', 'list']).children.length === 1;
  if (newer) {
    const works = await installAgain();
    assert.equal(works.code, 3);
    assert.equal(works.out, '', 'a working laptop is left alone');
    await hub.stop();
    assert.match((await installAgain()).out, /still paired, but your Hub didn't accept it[\s\S]*sudo vesperctl setup unpair/);
    assert.ok(paired(), 'a Hub that is off removes nobody');
    await hub.start();
    await signIn();
  }
  hub.ctl('pat', ['sync', 'remove', devices[0].device_id]);
  await sleep(2500);
  assert.equal(hub.json('pat', ['sync', 'status']).devices.length, 0, 'a laptop with the old token cannot come back');
  if (newer) {
    assert.ok(paired(), 'a removed laptop keeps its limits until someone installs Vesper again');
    assert.equal((await installAgain('alex')).out, '');
    assert.ok(paired(), "a child can't free it");
    assert.match((await installAgain()).out, /old pairing and limits were cleared/);
    assert.equal(kid.json('sam', ['sync', 'status']).role, 'standalone');
    assert.equal(kid.json('sam', ['kid', 'list']).children.length, 0);
    kid.ctl('sam', ['setup', 'join', HUB_URL]);
    await until('it can be claimed again', waiting);
  }
  hub.ctl('pat', ['setup', 'lan', '--disable']);
  assert.equal(hub.json('pat', ['setup', 'status']).web_access.lan_enabled, false);
});

test('the console adds children, changes the PIN and Wi-Fi access, and makes a new sync token', async () => {
  await web('POST', '/api/kids', { username: 'noa', uid: 3010, display_name: 'Noa' });
  assert.match(hub.ctl('pat', ['kid', 'list']), /Noa/);
  await web('POST', '/api/setup/lan', { enabled: true });
  assert.equal((await web('GET', '/api/setup/status')).web_access.lan_enabled, true);
  const onWifi = () => request('GET', `${HUB_URL}/api/pair/hub`).then((r) => r.status === 200, () => false);
  await until('the console on Home Wi-Fi', onWifi);
  await web('POST', '/api/setup/lan', { enabled: false });
  await until('Home Wi-Fi to close', async () => !(await onWifi()));
  const [one, two] = [await web('POST', '/api/sync/rotate-token'), await web('POST', '/api/sync/rotate-token')];
  assert.notEqual(one.sync_token, two.sync_token);
  await web('POST', '/api/settings/pin', { pin: '135790', current_pin: PIN });
  const login = (pin) => request('POST', 'http://127.0.0.1:8480/api/auth/login', { body: { pin } });
  assert.equal((await login(PIN)).status, 401, 'the old PIN stops working');
  assert.equal((await login('135790')).status, 200);
});

test('a headless install or update makes the folder for remote screen keys before Vesper starts', () => {
  const systemctl = path.join(kid.dir, 'bin/systemctl');
  const before = fs.readFileSync(systemctl);
  fs.writeFileSync(systemctl, '#!/bin/sh\n[ "$1" != restart ] || stat -c "%U %a" /etc/vesper/authorized_keys > /var/lib/keys-at-start\n');
  fs.rmSync(path.join(kid.dir, 'etc/vesper/authorized_keys'), { recursive: true, force: true });
  fs.mkdirSync(path.join(kid.dir, 'lib/src/bin'));
  for (const b of ['vesperd', 'vesperctl']) fs.copyFileSync(path.join(kid.dir, 'bin', b), path.join(kid.dir, 'lib/src/bin', b));
  const r = kid.run('root', ['bash', '/var/lib/src/packaging/install.sh', '--headless']);
  fs.writeFileSync(systemctl, before);
  assert.equal(r.code, 0, r.err);
  assert.equal(fs.readFileSync(path.join(kid.dir, 'lib/keys-at-start'), 'utf8'), 'root 755\n');
});

// Types a secret and one key at a prompt on a real terminal. Prints whether the secret was visible, and whether typing is afterwards.
const TYPE_SECRET = `
import os, pty, signal, sys, termios, time
key, command = sys.argv[1], sys.argv[2:]
screen, tty = pty.openpty()
pid = os.fork()
if pid == 0:
    signal.signal(signal.SIGINT, signal.SIG_DFL)
    os.login_tty(tty)
    os.execvp(command[0], command)
visible = lambda: bool(termios.tcgetattr(tty)[3] & termios.ECHO)
text = b""
while not text.endswith(b": "): text += os.read(screen, 4096)
end = time.monotonic() + 3
while visible() and time.monotonic() < end: time.sleep(0.02)
os.write(screen, b"73915946" + key.encode())
os.waitpid(pid, 0)
os.set_blocking(screen, False)
try:
    while True: text += os.read(screen, 4096)
except OSError: pass
print("shown" if b"73915946" in text else "hidden", "then", "shown" if visible() else "hidden")
`;

test('a PIN or passphrase is hidden while it is typed, and typing shows again afterwards', { skip: process.env.VESPER_KID_BIN && 'older versions show it' }, () => {
  const type = (key, ...args) => kid.run('sam', ['python3', '-c', TYPE_SECRET, key, 'vesperctl', ...args]);
  for (const [key, ...args] of [['\x03', 'pin', 'set'], ['\x03', 'pin', 'unlock'], ['\x03', 'hub', 'export', '/tmp/x'], ['\n', 'hub', 'import', '/etc/hostname']]) {
    const r = type(key, ...args);
    assert.equal(r.out.trim(), 'hidden then shown', `${JSON.stringify(key)} ${args.join(' ')}: ${r.err}`);
  }
});

/** Saves rules the way `ufw` does. `systemd-run` runs it here directly, as there is no systemd. */
const FAKE_UFW = `#!/usr/bin/env python3
import os, sys
path, args = '/etc/ufw/user.rules', sys.argv[1:]
if os.path.exists('/etc/ufw/broken'): sys.exit('ERROR: broken')
delete = args[0] == 'delete'
_, _, proto, _, net, _, _, _, port, *rest = args[delete:]
rule = f'### tuple ### allow {proto} {port} 0.0.0.0/0 any {net} in'
rules = [r for r in open(path).read().splitlines() if not (r + ' ').startswith(rule + ' ')]
if not delete: rules.append(rule + (f' comment={rest[1].encode().hex()}' if rest else ''))
open(path, 'w').write(''.join(r + chr(10) for r in rules))
`;
function addFirewall(machine, rules = []) {
  const etc = path.join(machine.dir, 'etc/ufw');
  fs.mkdirSync(etc, { recursive: true });
  fs.writeFileSync(path.join(etc, 'ufw.conf'), 'ENABLED=yes\n');
  fs.writeFileSync(path.join(etc, 'user.rules'), rules.map((x) => `${x}\n`).join(''));
  fs.writeFileSync(path.join(machine.dir, 'bin/ufw'), FAKE_UFW, { mode: 0o755 });
  fs.writeFileSync(path.join(machine.dir, 'bin/systemd-run'), '#!/bin/sh\nwhile [ "${1#--}" != "$1" ]; do shift; done\nexec "$@"\n', { mode: 0o755 });
  return () => fs.readFileSync(path.join(etc, 'user.rules'), 'utf8').trim().split('\n').filter(Boolean);
}

const FAKE_TAILSCALE = `#!/bin/sh
on=/var/lib/serve-on
case "$*" in
  "status --json") echo '{"BackendState":"Running","Self":{"DNSName":"new-hub.example.ts.net.","UserID":7},"User":{"7":{"LoginName":"${OWNER}"}}}' ;;
  "serve status --json") [ -e $on ] && echo '{"Web":{"new-hub.example.ts.net:8443":{"Handlers":{"/":{"Proxy":"unix:/run/vesper/web.sock"}}}}}' || echo '{}' ;;
  "serve --bg --https=8443 unix:/run/vesper/web.sock") vesperctl --local --json setup status > $on ;;
  *) exit 1 ;;
esac
`;

test('uninstalling Vesper removes the login gate, its firewall rules and keys, and stops at an old gate it cannot remove', () => {
  const pam = path.join(kid.dir, 'etc/pam.d/common-account');
  const uninstall = () => kid.run('root', ['bash', '/var/lib/src/packaging/install.sh', '--uninstall']);
  const original = fs.readFileSync(pam, 'utf8');
  fs.writeFileSync(pam, original.replace(/^account/m, 'account required pam_exec.so quiet stdout /usr/local/bin/vesper-pam-check\naccount'));
  const vesperctl = path.join(kid.dir, 'lib/src/bin/vesperctl');
  fs.rmSync(path.join(kid.dir, 'bin/vesperctl'));
  fs.renameSync(vesperctl, `${vesperctl}.off`);
  const programs = () => fs.readdirSync(path.join(kid.dir, 'bin'));
  const before = programs();
  assert.ok(before.includes('vesper-pam-check'));
  const stopped = uninstall();
  assert.notEqual(stopped.code, 0, 'stops when the old gate cannot be removed');
  assert.match(stopped.err, /login gate is still in .* No files were removed/s, 'says so');
  assert.deepEqual(programs(), before, 'and removes no files');
  // The one that came with the script is enough, when the installed one is missing.
  fs.renameSync(`${vesperctl}.off`, vesperctl);
  const rule = (port, comment) => `### tuple ### allow tcp ${port} 0.0.0.0/0 any 10.0.0.0/8 in comment=${Buffer.from(comment).toString('hex')}`;
  const rules = addFirewall(kid, [rule(9000, 'Mine'), rule(8480, 'Vesper Home Wi-Fi'), rule(822, 'Vesper Screen Assist')]);
  const keys = path.join(kid.dir, 'etc/vesper/authorized_keys');
  fs.mkdirSync(keys, { recursive: true });
  fs.writeFileSync(path.join(keys, 'alex'), 'ssh-ed25519 AAAA pat\n');
  const [installed, downloaded] = ['bin/vesperd', 'lib/src/bin/vesperd'].map((p) => path.join(kid.dir, p));
  const limit = path.join(kid.dir, 'etc/chromium/policies/managed/vesper.json');
  const cleansUp = (how) => {
    fs.mkdirSync(path.dirname(limit), { recursive: true });
    fs.writeFileSync(limit, '{}');
    const r = uninstall();
    assert.equal(r.code, 0, r.err);
    assert.ok(!fs.existsSync(limit), `browser limits go ${how}`);
    assert.equal(fs.readFileSync(pam, 'utf8'), original, `the login gate goes ${how}`);
    for (const u of ['root', 'sam', 'alex']) assert.equal(kid.pamLogin(u), 0, `${u} can still log in ${how}`);
    if (process.env.VESPER_KID_BIN) return;
    assert.deepEqual(rules(), [rule(9000, 'Mine')], `only its own firewall rules go ${how}`);
    assert.deepEqual(fs.readdirSync(keys), [], `and parents' keys ${how}`);
  };
  fs.renameSync(downloaded, `${downloaded}.off`);
  cleansUp('with only the installed vesperd, and only the downloaded vesperctl');
  fs.renameSync(`${downloaded}.off`, downloaded);
  fs.writeFileSync(installed, '#!/bin/sh\nexit 2\n', { mode: 0o755 });
  addFirewall(kid, [rule(9000, 'Mine'), rule(822, 'Vesper Screen Assist')]);
  fs.writeFileSync(path.join(keys, 'alex'), 'ssh-ed25519 AAAA pat\n');
  cleansUp('when the installed vesperd is too old to know how');
  assert.ok(!fs.existsSync(path.join(kid.dir, 'bin/vesper-pam-check')));

  // Without a vesperd that works, both scripts still take out the browser limits, and only those.
  fs.rmSync(downloaded);
  const limits = ['brave', 'chromium', 'opt/chrome', 'vivaldi'].map((b) => path.join(kid.dir, 'etc', b, 'policies/managed/vesper.json'));
  limits.push(...['removed-files', 'defaults/pref/vesper.js'].map((f) => path.join(kid.dir, 'etc/firefox', f)));
  const firefox = path.join(kid.dir, 'etc/firefox/policies/policies.json');
  const [ours, theirs] = [{ policies: {}, vesper: {} }, { policies: { DisablePocket: true } }].map((p) => JSON.stringify(p, null, 2));
  for (const f of [...limits, firefox]) fs.mkdirSync(path.dirname(f), { recursive: true });
  const removals = { 'install.sh': () => {
    fs.writeFileSync(installed, '#!/bin/sh\nexit 2\n', { mode: 0o755 });
    return uninstall();
  }, 'vesper.install': () => kid.run('root', ['bash', '-c', '. /var/lib/src/packaging/vesper.install && pre_remove']) };
  for (const [script, remove] of Object.entries(removals)) {
    for (const [now, kept, after] of [[ours, theirs, theirs], [ours, null, null], [theirs, null, theirs]]) {
      for (const f of limits) fs.writeFileSync(f, '{}');
      fs.writeFileSync(firefox, now);
      if (kept) fs.writeFileSync(`${firefox}.before-vesper`, kept);
      const r = remove();
      assert.equal(r.code, 0, r.err);
      assert.deepEqual(limits.filter((f) => fs.existsSync(f)), [], script);
      assert.equal(fs.existsSync(firefox) ? fs.readFileSync(firefox, 'utf8') : null, after, script);
      assert.ok(!fs.existsSync(`${firefox}.before-vesper`), script);
    }
  }
});

test("removing the Arch package takes Vesper out of everyone's Omarchy bar, and an update doesn't", () => {
  const id = 'dev.deusvult.vesper', packaged = '/usr/share/vesper/omarchy-plugin';
  const json = (...right) => `${JSON.stringify({ version: 1, bar: { layout: { left: [{ id: 'omarchy.menu' }], right } }, plugins: [{ id: 'mine' }] }, null, 2)}\n`;
  const [withVesper, without] = [json({ id: 'omarchy.tray' }, { id }, 'clock'), json({ id: 'omarchy.tray' }, 'clock')];
  const cfg = (u) => path.join(kid.dir, 'home', u, '.config/omarchy');
  const set = (u, text, target = packaged) => {
    fs.rmSync(cfg(u), { recursive: true, force: true });
    kid.run(u, ['mkdir', '-p', `/home/${u}/.config/omarchy/plugins`]);
    kid.run(u, ['ln', '-s', target, `/home/${u}/.config/omarchy/plugins/${id}`]);
    if (text != null) kid.run(u, ['tee', `/home/${u}/.config/omarchy/shell.json`], { input: text });
  };
  const now = (u) => [fs.readFileSync(path.join(cfg(u), 'shell.json'), 'utf8'), fs.existsSync(path.join(cfg(u), 'plugins')) && fs.readdirSync(path.join(cfg(u), 'plugins')).length, fs.readdirSync(cfg(u)).length];
  const script = (step) => { const r = kid.run('root', ['bash', '-c', `. /var/lib/src/packaging/vesper.install && ${step}`]); assert.equal(r.code, 0, r.err); };

  for (const u of ['sam', 'alex']) set(u, withVesper);
  script('pre_upgrade && post_upgrade');
  for (const u of ['sam', 'alex']) assert.deepEqual(now(u), [withVesper, 1, 2], `${u} keeps it after an update`);
  script('pre_remove');
  for (const u of ['sam', 'alex']) assert.deepEqual(now(u), [without, 0, 2], u);
  assert.equal(fs.statSync(path.join(cfg('alex'), 'shell.json')).uid, fs.statSync(path.join(kid.dir, 'home/alex')).uid);

  set('sam', withVesper, '/home/sam/src/vesper');
  set('alex', `${withVesper}{ "bar": `);
  script('pre_remove');
  assert.deepEqual(now('sam'), [withVesper, 1, 2], "a developer's own link stays");
  assert.deepEqual(now('alex'), [`${withVesper}{ "bar": `, 0, 2], 'a file that is not JSON is left alone');

  // A child can't make root change a file for them, or keep the removal from finishing.
  const secret = path.join(kid.dir, 'etc/parents.json');
  fs.writeFileSync(secret, withVesper, { mode: 0o644 });
  set('alex');
  kid.run('alex', ['ln', '-s', '/etc/parents.json', '/home/alex/.config/omarchy/shell.json']);
  script('pre_remove');
  assert.equal(fs.readFileSync(secret, 'utf8'), withVesper);
  fs.rmSync(secret);
  set('alex');
  kid.run('alex', ['mkfifo', '/home/alex/.config/omarchy/shell.json']);
  set('sam', withVesper);
  script('pre_remove');
  assert.deepEqual(now('sam'), [without, 0, 2], 'the others are still done');
  for (const u of ['sam', 'alex']) fs.rmSync(path.join(kid.dir, 'home', u, '.config/omarchy'), { recursive: true });
});

test('a new Hub asks only for a PIN, prints the address to open, and is set up once', { skip: process.env.VESPER_HUB_BIN && 'older Hubs have no setup command' }, async () => {
  hub.refused('root', ['setup', 'hub', '--owner', 'robin@example.com'], /already belongs to/);
  await hub.stop();
  const start = async (name) => {
    fresh?.daemon.kill('SIGKILL');
    fresh?.keeper.kill('SIGKILL');
    fresh = new Machine(name, [['pat', 3000, true], ['alex', 3001]], defaultBin, ['--headless']);
    await fresh.start();
  };
  const setup = (input, args = []) => fresh.run('root', ['vesperctl', 'setup', 'hub', ...args], { input, env: { SUDO_USER: 'pat' } });
  const state = () => { const s = fresh.json('pat', ['setup', 'status']); return { owner: s.owner?.display_name, pin: s.pin_configured, lan: s.web_access.lan_enabled, login: s.owner?.tailscale_login, guardians: s.co_guardians }; };

  await start('new-hub');
  const firewall = addFirewall(fresh);
  const untouched = state();
  assert.equal(untouched.owner, undefined);
  for (const u of ['alex', 'pat']) fresh.refused(u, ['setup', 'hub'], /sudo vesperctl setup hub/);
  assert.match(setup(`${PIN}\n`, ['--tailscale']).err, /Tailscale is not ready/);
  assert.match(setup('\n').out, /Nothing is set up yet/);
  assert.notEqual(setup('12\n').code, 0, 'a short PIN is refused');
  assert.deepEqual(state(), untouched, 'a setup that stops early changes nothing and can run again');

  const wifi = setup(`${PIN}\n`);
  assert.equal(wifi.code, 0, wifi.err);
  assert.ok(wifi.out.includes(HUB_URL), wifi.out);
  await until('the new Hub on Home Wi-Fi', async () => (await request('POST', `${HUB_URL}/api/auth/login`, { body: { pin: PIN } })).status === 200);
  assert.equal(firewall().length, 6, 'its firewall lets home Wi-Fi in');
  assert.doesNotMatch(wifi.err, /firewall/);
  const claimed = state();
  assert.deepEqual([claimed.owner, claimed.guardians], ['Pat', []]);
  fs.writeFileSync(path.join(fresh.dir, 'bin/tailscale'), FAKE_TAILSCALE, { mode: 0o755 });
  assert.match(setup('135790\n', ['--owner', 'robin@example.com']).err, /already belongs to Pat/);
  assert.deepEqual(state(), claimed, 'a Hub with an owner is left alone');
  assert.ok(!fs.existsSync(path.join(fresh.dir, 'lib/serve-on')));

  await start('tailscale-hub');
  fs.writeFileSync(path.join(fresh.dir, 'bin/tailscale'), FAKE_TAILSCALE, { mode: 0o755 });
  // In a terminal the PIN is typed twice, and again after a typo.
  const tailscale = fresh.run('root', ['script', '-qefc', 'vesperctl setup hub', '/dev/null'], { input: `135790\n135791\n${PIN}\n${PIN}\n`, env: { SUDO_USER: 'pat' } });
  assert.equal(tailscale.code, 0, tailscale.out);
  assert.match(tailscale.out, /two PINs are different/);
  assert.equal((await request('POST', 'http://127.0.0.1:8480/api/auth/login', { body: { pin: PIN } })).status, 200);
  assert.match(tailscale.out, /https:\/\/new-hub\.example\.ts\.net:8443/);
  assert.equal(state().lan, false, 'Home Wi-Fi stays closed when Tailscale works');
  const whenOpened = JSON.parse(fs.readFileSync(path.join(fresh.dir, 'lib/serve-on'), 'utf8')).data.payload;
  assert.equal(whenOpened.owner.tailscale_login, OWNER, 'the parent is known before Tailscale lets anyone in');

  // An install script with no terminal reads the PIN from /dev/null.
  await start('unattended-hub');
  fs.writeFileSync(path.join(fresh.dir, 'bin/tailscale'), FAKE_TAILSCALE, { mode: 0o755 });
  assert.match(setup('', []).out, /Nothing is set up yet/, 'without --tailscale it still needs a PIN');
  assert.equal(state().owner, undefined);
  const unattended = setup('', ['--owner', 'robin@example.com', '--tailscale']);
  assert.equal(unattended.code, 0, unattended.err);
  assert.match(unattended.out, /as robin@example\.com, open:\s+https:\/\/new-hub[\s\S]*No Parent PIN is set/);
  assert.deepEqual([state().login, state().pin, state().lan], ['robin@example.com', false, false]);
});

test('turning on Home Wi-Fi opens the firewall to home networks only, and turning it off closes it', async () => {
  if (hub.daemon.exitCode === null) await hub.stop(); // It has the same port. The test above stops it, but is skipped for older Hubs.
  fresh?.daemon.kill('SIGKILL');
  fresh?.keeper.kill('SIGKILL');
  fresh = new Machine('firewall-hub', [['pat', 3000, true], ['alex', 3001]], defaultBin, ['--headless']);
  await fresh.start();
  const mine = ['### tuple ### allow tcp 22 0.0.0.0/0 any 0.0.0.0/0 in', '### tuple ### allow tcp 8480 0.0.0.0/0 any 10.0.0.0/8 in'];
  const firewall = addFirewall(fresh, mine);
  const added = () => firewall().filter((x) => !mine.includes(x));
  const problem = () => fresh.json('pat', ['setup', 'status']).web_access.lan_problem;
  fresh.ctl('pat', ['setup', 'claim-owner', '--display-name', 'Pat']);
  fresh.ctl('pat', ['pin', 'set'], { input: `${PIN}\n` });

  fresh.refused('alex', ['setup', 'lan', '--enable'], /parent|admin|allowed|permission/i);
  assert.deepEqual(firewall(), mine, 'a child cannot open it');

  fresh.ctl('pat', ['setup', 'lan', '--enable']);
  const tag = `comment=${Buffer.from('Vesper Home Wi-Fi').toString('hex')}`;
  const rule = (proto, port, net) => `### tuple ### allow ${proto} ${port} 0.0.0.0/0 any ${net} in ${tag}`;
  const nets = ['192.168.0.0/16', '10.0.0.0/8', '172.16.0.0/12'];
  const all = (port) => nets.flatMap((n) => [rule('tcp', port, n), rule('udp', 8481, n)]).sort();
  assert.deepEqual(added().sort(), all(8480).filter((x) => x !== rule('tcp', 8480, '10.0.0.0/8')), 'and a rule the parent already has stays theirs');
  assert.equal(problem(), undefined);
  fresh.ctl('pat', ['setup', 'lan', '--enable', '--port', '8490']);
  assert.deepEqual(added().sort(), all(8490).sort(), 'the rules move with the port');

  // A parent's own block wins, and Vesper says so instead of removing it.
  const rulesFile = path.join(fresh.dir, 'etc/ufw/user.rules');
  fs.writeFileSync(rulesFile, `### tuple ### deny tcp 8490 0.0.0.0/0 any 0.0.0.0/0 in\n${firewall().join('\n')}\n`);
  assert.equal(problem(), 'firewall');
  assert.match(fresh.ctl('pat', ['setup', 'lan', '--enable']), /firewall keeps phones and laptops out/);
  assert.match(firewall()[0], /deny/);
  fs.writeFileSync(rulesFile, `${firewall().slice(1).join('\n')}\n`);

  const pass = path.join(fresh.dir, 'home/pat/pass');
  fs.writeFileSync(pass, 'correct horse battery\n', { mode: 0o600 });
  fs.chownSync(pass, 3000, 3000);
  fresh.ctl('pat', ['hub', 'export', '/home/pat/hub.vesper', '--passphrase-file', '/home/pat/pass']);
  fresh.ctl('pat', ['setup', 'lan', '--disable', '--port', '8480']);
  assert.deepEqual(firewall(), mine, 'only the rules Vesper added are removed');

  // Another program has the port: Vesper opens nothing for it.
  const other = http.createServer((_, res) => res.end('another program'));
  await new Promise((resolve) => other.listen(8490, '0.0.0.0', resolve));
  try {
    fresh.refused('pat', ['setup', 'lan', '--enable', '--port', '8490'], /another program/);
    fresh.ctl('pat', ['hub', 'import', '/home/pat/hub.vesper', '--passphrase-file', '/home/pat/pass']);
    assert.equal(fresh.json('pat', ['setup', 'status']).web_access.local_port, 8480, 'an import stays on a port that works');
    assert.ok(!firewall().some((x) => x.includes('8490')));
    assert.match(fresh.ctl('pat', ['audit', '--limit', '20']), /used port 8490, but another program has it/);
  } finally { other.closeAllConnections(); await new Promise((resolve) => other.close(resolve)); }
  fresh.ctl('pat', ['hub', 'import', '/home/pat/hub.vesper', '--passphrase-file', '/home/pat/pass']);
  assert.deepEqual(added().sort(), all(8490).sort(), 'an import opens the port it brings');
  assert.equal(problem(), undefined);

  // Vesper was stopped partway through a change. It finishes at its next start, or says that home Wi-Fi is kept out.
  const broken = path.join(fresh.dir, 'etc/ufw/broken');
  const stoppedWith = async (rules) => {
    const exited = new Promise((resolve) => fresh.daemon.once('exit', resolve));
    fresh.daemon.kill('SIGKILL');
    await exited;
    fs.writeFileSync(rulesFile, [...mine, ...rules].map((x) => `${x}\n`).join(''));
    await fresh.start();
  };
  const settled = (what, rules) => until(what, () => assert.deepEqual(added().sort(), rules) ?? true);
  await stoppedWith(all(8490).slice(0, 4));
  await settled('the missing rules', all(8490));
  await stoppedWith([...all(8490).slice(2), rule('tcp', 8480, nets[0])]);
  await settled('the old port to close and the new one to open', all(8490));
  fs.writeFileSync(broken, '');
  const homeOut = all(8490).filter((x) => x !== rule('tcp', 8490, nets[0]));
  await stoppedWith(homeOut);
  await until('a failed try', () => fresh.json('pat', ['audit', '--limit', '3']).entries.some((e) => e.action === 'firewall_failed' && e.actor === 'system'));
  assert.equal(problem(), 'firewall', 'the rule for this home is missing');
  fs.rmSync(broken);
  await stoppedWith([]);
  await sleep(500);
  assert.deepEqual(firewall(), mine, 'a restart alone never opens a closed firewall');
  fresh.ctl('pat', ['setup', 'lan', '--disable']);
  await stoppedWith(homeOut);
  await settled('the rest to close', []);

  fs.writeFileSync(broken, '');
  fresh.ctl('pat', ['setup', 'lan', '--enable', '--port', '8492']);
  assert.equal(problem(), 'firewall');
  const audit = fresh.json('pat', ['audit', '--limit', '50']).entries.filter((e) => e.action.startsWith('firewall_'));
  assert.ok(audit.some((e) => e.action === 'firewall_opened' && e.actor === 'pat') && audit.some((e) => e.action === 'firewall_closed'), JSON.stringify(audit));
  assert.ok(audit.some((e) => e.action === 'firewall_failed'), JSON.stringify(audit));
});

// --- Moving the Hub -----------------------------------------------------------------------------

test('a Hub moves to a new computer with one approval, and its laptop follows without pairing', { skip: (process.env.VESPER_HUB_BIN || process.env.VESPER_KID_BIN) && 'older versions cannot move' }, async () => {
  for (const m of [hub, kid, fresh]) m?.daemon.kill('SIGKILL');
  const machine = async (...args) => { const m = new Machine(...args); movers.push(m); await m.start(); return m; };
  const old = await machine('old-hub', [['pat', 3000, true], ['alex', 3001], ['leo', 3002]], defaultBin, ['--headless']);
  // Number 3001 is somebody else here, and Leo has another number.
  const next = await machine('new-server', [['pat', 3000, true], ['guest', 3001], ['leo', 3005]], defaultBin, ['--sync-role', 'hub', '--headless', '--device-name', 'new-server'], '192.168.77.2');
  const laptop = await machine('laptop', [['sam', 3000, true], ['alex', 3001]], defaultBin, ['--no-local-web', '--sync-interval-secs', '1']);
  old.ctl('pat', ['setup', 'claim-owner', '--display-name', 'Pat', '--tailscale-login', OWNER]);
  old.ctl('pat', ['pin', 'set'], { input: `${PIN}\n` });
  old.ctl('pat', ['setup', 'lan', '--enable']);
  for (const u of ['alex', 'leo']) old.ctl('pat', ['kid', 'add', u]);
  old.ctl('pat', ['schedule', 'set', 'alex', '--weekday', '45', '--weekend', '45', '--window', '00:00-23:59']);
  old.ctl('pat', ['schedule', 'set', 'leo', '--weekday', 'unlimited', '--weekend', 'unlimited', '--window', '00:00-00:01', '--weekend-window', '00:00-00:01']); // It is past Leo's bedtime.

  const api = (route, body, headers) => request(body ? 'POST' : 'GET', `http://127.0.0.1:8480${route}`, { body, headers });
  const session = async () => ({ Cookie: (await api('/api/auth/login', { pin: PIN })).headers['set-cookie'][0].split(';')[0] });
  const parent = await session();
  // Leo may not sign in at bedtime, on whichever computer is the Hub.
  assert.equal((await request('PUT', 'http://127.0.0.1:8480/api/kids/leo/bedtime-no-login', { body: { enabled: true }, headers: parent })).status, 200);
  const switches = (m) => Object.fromEntries(m.json('pat', ['--local', 'status']).children.map((c) => [c.child.username, c.bedtime_no_login]));
  const refusedNow = (m) => m.run('root', ['cat', '/run/vesper/no-login']).out;
  await until('Leo refused on the Hub', () => refusedNow(old) === 'leo\n');

  laptop.ctl('sam', ['setup', 'join', HUB_URL]);
  const dev = await until('the laptop to appear', () => old.json('pat', ['sync', 'unclaimed']).devices[0]);
  await api('/api/pair/challenge', { device_id: dev.device_id, kids: ['alex'], prefer_lan: true }, parent);
  const { code } = await until('its code', () => { const c = laptop.json('sam', ['setup', 'pair-code']); return c.code && c.challenge_hub_name && c; });
  await until('pairing', () => old.run('pat', ['vesperctl', 'sync', 'approve', dev.device_id, code.replace(/\D/g, ''), '--kid', 'alex', '--lan']).code === 0);
  const limit = () => laptop.json('sam', ['--local', 'status']).children[0]?.access.daily_limit_secs;
  await until('limits on the laptop', () => limit() === 2700);

  /** What a parent sees who presses Enter at the PIN question on the new computer. */
  const move = (to = next) => {
    const [bin, args] = to.wrap('root', ['script', '-qefc', 'vesperctl setup hub', '/dev/null']);
    const p = spawn(bin, args, { stdio: ['pipe', 'pipe', 'pipe'] });
    const m = { out: '', p, done: new Promise((r) => p.on('exit', r)) };
    p.stdout.on('data', (d) => { m.out += d; });
    p.stdin.write('\n');
    return m;
  };
  const asked = (m) => until('the request with the same code', async () => {
    const shown = m.out.match(/(\d{3}) (\d{3})/);
    const [req] = (await api('/api/overview', undefined, parent)).json.moves;
    return shown && req && shown[1] + shown[2] === req.code && req;
  }, 60_000);

  const refused = move();
  await api(`/api/moves/${(await asked(refused)).request_id}`, { approve: false }, parent);
  await refused.done;
  assert.match(refused.out, /refused the move[\s\S]*Nothing is set up yet/);
  assert.ok(!next.json('pat', ['setup', 'status']).owner);
  old.ctl('pat', ['kid', 'list']);
  const stillRefused = () => { assert.deepEqual([switches(old), refusedNow(old), refusedNow(next)], [{ alex: false, leo: true }, 'leo\n', '']); };
  stillRefused();

  const { token } = (await api('/api/tokens', { label: 'Sam PC' }, parent)).json.data?.payload ?? {};
  laptop.ctl('sam', ['login', HUB_URL], { input: `${token}\n`, env: { VESPER_GUARDIAN_TOKEN: token } });
  await old.stop(); await old.start(); // Forgets that this address was just refused.
  Object.assign(parent, await session());
  // Sam's tray listens for requests all the time.
  const listen = (seen = { out: '' }) => { const p = spawn(...laptop.wrap('sam', ['vesperctl', 'watch'])); p.stdout.on('data', (d) => { seen.out += d; }); return Object.assign(seen, { p }); };
  const listening = listen();
  // Its firewall opens before the old Hub checks that it can reach it, and closes again when the move fails.
  const firewall = addFirewall(next);
  const unreachable = path.join(old.dir, 'bin/curl');
  fs.writeFileSync(unreachable, '#!/bin/sh\ncase "$*" in *move/check*) exit 7;; *) exec /usr/bin/curl "$@";; esac\n', { mode: 0o755 });
  const failing = move();
  const failed = await api(`/api/moves/${(await asked(failing)).request_id}`, { approve: true, pin: PIN }, parent);
  assert.equal(failed.status, 200, failed.text);
  assert.notEqual(await failing.done, 0);
  assert.match(failing.out, /The Hub did not move/);
  const changes = next.json('pat', ['audit', '--limit', '50']).entries.map((e) => e.action).filter((a) => a.startsWith('firewall_'));
  assert.deepEqual(changes.sort(), ['firewall_closed', 'firewall_opened']);
  assert.deepEqual(firewall(), []);
  old.ctl('pat', ['kid', 'list']);
  stillRefused();
  fs.rmSync(unreachable);

  const moving = move();
  const { request_id } = await asked(moving);
  assert.equal(listening.p.exitCode, null);
  assert.deepEqual(firewall(), [], 'not before a parent allows the move');
  const wrong = await api(`/api/moves/${request_id}`, { approve: true }, parent);
  assert.equal(wrong.status, 403, wrong.text);
  assert.equal((await api(`/api/moves/${request_id}`, { approve: true, pin: '000000' }, parent)).status, 401);
  const allowed = await api(`/api/moves/${request_id}`, { approve: true, pin: PIN }, parent);
  assert.equal(allowed.status, 200, allowed.text);
  assert.equal(await moving.done, 0, `${moving.out}\n${fs.readFileSync(`${next.dir}/vesperd.log`, 'utf8').slice(-3000)}`);
  assert.match(moving.out, /This computer is your Vesper Hub now/);
  assert.equal(firewall().filter((x) => /^### tuple ### allow (tcp 8480|udp 8481) .* in comment=/.test(x)).length, 6, firewall().join('\n'));

  assert.match(moving.out, /Limits now also apply to these accounts on this computer[^\n]*: leo/);
  old.refused('pat', ['schedule', 'set', 'alex', '--weekday', '600'], /moved to another computer/);
  // The old Hub gives out nothing any more: no pairing, no sign-in for another computer, no second move.
  assert.equal((await api('/api/pair/hub')).status, 404);
  assert.equal((await api('/api/pair/announce', {})).status, 403);
  assert.equal((await api('/api/sign-in/start', { commitment: 'a'.repeat(64), computer: 'den-pc', username: 'sam' })).status, 409);
  // A parent's computer follows on its next command, and remembers.
  assert.match(laptop.ctl('sam', ['kid', 'list']), /leo/i);
  assert.equal(JSON.parse(fs.readFileSync(`${laptop.dir}/home/sam/.config/vesper/client.json`, 'utf8')).hub_url, 'http://192.168.77.2:8480');
  await until('the old Hub to end that connection', () => listening.p.exitCode !== null, 40_000);
  const listeningThere = listen();
  assert.equal(next.json('pat', ['setup', 'status']).owner.tailscale_login, OWNER);
  const numbers = Object.fromEntries(next.json('pat', ['kid', 'list']).children.map((c) => [c.username, c.uid]));
  assert.equal(numbers.leo, 3005, "limits follow the account's name");
  assert.ok(numbers.alex >= 1_000_000, 'and never land on whoever has that number here');
  // The switch came along, so Leo is refused here too, and nobody else. The dry run needs its login files changed by hand.
  assert.deepEqual(switches(next), { alex: false, leo: true });
  await until('Leo refused on the new Hub', () => refusedNow(next) === 'leo\n');
  next.ctl('root', ['--local', 'setup', 'pam', '--enable', '--for-switch']);
  assert.deepEqual(['root', 'pat', 'guest', 'leo'].map((u) => next.pamLogin(u) === 0), [true, true, true, false]);
  next.ctl('pat', ['schedule', 'set', 'alex', '--weekday', '30', '--weekend', '30', '--window', '00:00-23:59']);
  await until("the laptop to get the new Hub's limits", () => limit() === 1800, 60_000);
  laptop.ctl('alex', ['requests', 'submit', '5']);
  await until('sam to hear of the request', () => /"alex"/.test(listeningThere.out) && /request/i.test(listeningThere.out), 30_000);
  listeningThere.p.kill();
  assert.equal(laptop.json('sam', ['--local', 'sync', 'status']).hub_url, 'http://192.168.77.2:8480');

  // A parent takes charge again on the old computer while the new one is on. The new one has stopped by the answer.
  const again = await session();
  const overview = async () => (await api('/api/overview', undefined, again)).json;
  const limits = (m, minutes) => m.run('pat', ['vesperctl', 'schedule', 'set', 'alex', '--weekday', minutes, '--weekend', minutes, '--window', '00:00-23:59']);
  assert.equal((await overview()).moved.computer, 'new-server');
  assert.equal((await api('/api/hub/take-back', {}, again)).status, 403);
  assert.equal((await api('/api/hub/take-back', { pin: PIN }, again)).status, 200);
  assert.match(limits(next, '600').err, /Another copy of this Hub/);
  assert.equal(limits(old, '20').code, 0);
  assert.equal((await overview()).other_copy_on, null, 'nothing to warn about');
  assert.deepEqual([switches(old), refusedNow(old)], [{ alex: false, leo: true }, 'leo\n'], 'taking charge again keeps the switch');
  await until('the laptop to come back', () => limit() === 1200, 60_000);

  // On the new computer a parent says that one is theirs after all, and the old one stops.
  const there = (route, body) => {
    const r = next.run('root', ['curl', '-sS', '-c', '/run/jar', '-b', '/run/jar', '-H', 'Content-Type: application/json', ...(body ? ['-d', JSON.stringify(body)] : []), `http://127.0.0.1:8480${route}`]);
    return JSON.parse(r.out || JSON.stringify(r.err));
  };
  there('/api/auth/login', { pin: PIN });
  const { replaced_by: seen } = there('/api/overview');
  assert.deepEqual([seen.device, seen.url], ['', HUB_URL]);
  assert.equal(there('/api/hub/use', { pin: PIN }).ok, true);
  assert.match(limits(old, '600').err, /Another copy of this Hub/);
  assert.equal(limits(next, '25').code, 0);
  await until('the laptop to follow the new computer again', () => limit() === 1500, 60_000);

  // The new computer breaks. The old one takes over without its answer, and warns until it has heard from it.
  await next.stop();
  assert.equal((await api('/api/hub/use', { pin: PIN }, again)).status, 200);
  assert.ok((await overview()).other_copy_on);
  assert.equal(limits(old, '20').code, 0);
  await until('the laptop to come back once more', () => limit() === 1200, 60_000);
  assert.equal((await api('/api/hub/other-is-off', {}, again)).status, 200);
  assert.equal((await overview()).other_copy_on, null, 'a parent said it stays off');
  // Switched on again, it hears that it isn't in charge, and the laptop stays.
  await next.start();
  await until('the new computer to stop', () => /Another copy of this Hub/.test(limits(next, '600').err), 20_000);
  assert.equal(limits(old, '20').code, 0);
  await sleep(2000);
  assert.equal(limit(), 1200);
  await next.stop();

  // Another try, with a third computer. It stops just before it hears that the old Hub stepped down, and starts
  // again without its network. Giving up now would leave no Hub at all.
  // Its Leo is an administrator, whom the switch never refuses.
  const third = await machine('third-server', [['pat', 3000, true], ['leo', 3001, true]], defaultBin, ['--sync-role', 'hub', '--headless', '--device-name', 'third-server'], '192.168.77.3');
  const wrapper = path.join(third.dir, 'bin/curl');
  fs.writeFileSync(wrapper, '#!/bin/sh\ncase "$*" in *step-down*) /usr/bin/curl "$@" >/dev/null; kill -9 $PPID;; *) exec /usr/bin/curl "$@";; esac\n', { mode: 0o755 });
  Object.assign(parent, await session());
  const last = move(third);
  const lastAsk = await asked(last);
  const stopped = new Promise((r) => third.daemon.once('exit', r));
  assert.equal((await api(`/api/moves/${lastAsk.request_id}`, { approve: true, pin: PIN }, parent)).status, 200);
  await stopped;
  fs.rmSync(wrapper);
  const wifi = (...args) => execFileSync('nsenter', ['-t', third.pid, '-n', 'ip', 'addr', ...args, '192.168.77.3/24', 'dev', 'home0']);
  wifi('del');
  await third.start();
  await sleep(3000);
  assert.ok(fs.existsSync(path.join(third.dir, 'lib/vesper/incoming-hub.db')), 'it keeps its copy until the old Hub answers');
  wifi('add');
  assert.equal(await last.done, 0, last.out);
  await until('the laptop to follow the third computer', () => laptop.json('sam', ['--local', 'sync', 'status']).hub_url === 'http://192.168.77.3:8480', 60_000);
  assert.equal(limit(), 1200, 'with the limits it had');
  assert.deepEqual([switches(third), refusedNow(third)], [{ alex: false, leo: true }, '']);

  // Once everything followed, the old computer is emptied and becomes a child's computer like any other.
  Object.assign(parent, await session());
  assert.deepEqual((await api('/api/overview', undefined, parent)).json.moved.children_here, ['Alex', 'Leo']);
  assert.equal((await api('/api/hub/erase', {}, parent)).status, 403);
  await third.stop();
  const early = await api('/api/hub/erase', { pin: PIN }, parent);
  assert.equal(early.status, 409, 'not while it may be the only copy');
  await third.start();
  // While everyone on the tailnet could still open this console, it keeps its owner, its PIN and its data.
  const tailscale = (off) => fs.writeFileSync(path.join(old.dir, 'bin/tailscale'), `#!/bin/sh
echo "$*" >> /run/ts-calls
case "$*" in
  "serve status --json") [ -e /run/ts-off ] && echo '{}' || echo '{"Web":{"old-hub.example.ts.net:8443":{"Handlers":{"/":{"Proxy":"unix:/run/vesper/web.sock"}}}}}';;
  "serve --https=8443 off") ${off};;
  *) exit 1;;
esac
`, { mode: 0o755 });
  const closed = () => old.run('root', ['grep', '-c', 'off', '/run/ts-calls']).out.trim();
  const refusedErase = async (why) => {
    const r = await api('/api/hub/erase', { pin: PIN }, parent);
    assert.equal(r.status, 409, r.text);
    assert.match(r.json.error, why);
    assert.ok(old.json('pat', ['setup', 'status']).owner);
    assert.equal((await api('/api/hub/erase', {}, parent)).status, 403, 'the PIN is still there');
  };
  tailscale('touch /run/ts-off');
  await refusedErase(/Nothing was erased[\s\S]*sudo tailscale serve --https=8443 off/);
  assert.equal(closed(), '0', 'a dry run leaves Tailscale alone');
  // From here on this Hub changes its computer, as an installed one does.
  await old.stop();
  old.live = true;
  fs.writeFileSync(path.join(old.dir, 'bin/nft'), '#!/bin/sh\n', { mode: 0o755 });
  await old.start();
  Object.assign(parent, await session());
  tailscale('echo "backend error" >&2; exit 1');
  await refusedErase(/Nothing was erased[\s\S]*backend error[\s\S]*sudo tailscale serve --https=8443 off/);
  tailscale('exec sleep 90');
  await refusedErase(/Nothing was erased[\s\S]*no answer in 10 seconds/);
  tailscale('true');
  await refusedErase(/Nothing was erased[\s\S]*did not close it/);
  fs.writeFileSync(path.join(old.dir, 'bin/tailscale'), '#!/bin/sh\necho "failed to connect to local tailscaled" >&2; exit 1\n', { mode: 0o755 });
  await refusedErase(/Nothing was erased[\s\S]*start Tailscale/);
  tailscale('touch /run/ts-off');
  const files = () => ['state.db', 'state.db-wal'].map((f) => path.join(old.dir, 'lib/vesper', f)).filter((f) => fs.existsSync(f)).map((f) => fs.readFileSync(f, 'latin1')).join('');
  const [, key] = files().match(/key_der":"[0-9a-f]{80}([0-9a-f]{60})/);
  const oldFirewall = addFirewall(old, firewall());
  assert.equal(oldFirewall().length, 6);
  assert.equal((await api('/api/hub/erase', { pin: PIN }, parent)).status, 200);
  assert.ok(old.run('root', ['test', '-e', '/run/ts-off']).code === 0, 'the Tailscale address is closed');
  assert.deepEqual(oldFirewall(), [], 'and the firewall');
  // A laptop that still asks here can make this computer create a new key, which is harmless.
  assert.ok(!files().includes(key), "the Hub's key is gone");
  assert.doesNotMatch(files(), /parent_pin_hash|hub_moved_to|\balex\b/, "and the family's data");
  assert.ok(!old.json('pat', ['setup', 'status']).owner);
  assert.equal(old.json('pat', ['sync', 'status']).role, 'standalone');
  old.ctl('pat', ['setup', 'join', 'http://192.168.77.3:8480']);
  const back = await until('the old computer to ask to be connected', () => third.json('pat', ['sync', 'unclaimed']).devices.find((d) => d.hostname === 'old-hub'));
  assert.ok(back.candidate_users.some((c) => c.username === 'alex'));
});
