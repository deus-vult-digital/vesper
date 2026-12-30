.pragma library

var MAX_TEXT_LEN = 240;
var MAX_NOTE_LEN = 160;
var MAX_PAYLOAD_BYTES = 16384;

/** Whether a parent's lock still has to come on, on every computer or on one that is online. */
function isLockPending(devices) {
  var all = listOf(devices).map(function(d) { return objectOr(d, {}); });
  var waiting = all.filter(function(d) { return d.done !== true; });
  return waiting.length > 0 && (waiting.length === all.length || waiting.some(function(d) { return d.online === true; }));
}

function sanitizePlainText(value, maxLen) {
  var limit = typeof maxLen === "number" && maxLen > 0 ? maxLen : MAX_TEXT_LEN;
  var text = value === undefined || value === null ? "" : String(value);
  // Strip control chars (except single spaces) and neutralize markup angle brackets
  // before text reaches tooltips, notifications, or shared Omarchy components.
  text = text.replace(/[\x00-\x1F\x7F]/g, " ");
  text = text.replace(/[<>]/g, "");
  text = text.replace(/\s+/g, " ").trim();
  if (text.length > limit) {
    text = text.slice(0, Math.max(0, limit - 1)).trim() + "\u2026";
  }
  return text;
}

function refreshInterval(value) {
  var n = Number(value);
  if (!isFinite(n)) return 30;
  return Math.max(5, Math.min(120, Math.round(n)));
}

function defaultState() {
  return {
    daemonReachable: false,
    daemonVersion: "",
    clientVersion: "",
    remoteHub: false,
    movedTo: "",
    releaseCurrentVersion: "",
    releaseLatestVersion: "",
    releaseUpdateAvailable: false,
    releaseSource: "",
    releaseUrl: "",
    releaseHubDeviceName: "",
    releaseFleetChecked: false,
    releaseOutdatedDevices: [],
    managed: false,
    isAdmin: false,
    callerIsChild: false,
    allowed: true,
    online: false,
    sessionLocked: false,
    idle: false,
    username: "",
    displayName: "",
    activeSecsToday: 0,
    dailyLimitSecs: -1,
    bonusSecsToday: 0,
    remainingSecs: -1,
    warningLevel: "none",
    lockReason: "",
    nextAllowed: "",
    limitedByWindow: false,
    windowEndsAt: "",
    pendingRequests: 0,
    pendingRequestItems: [],
    requestAllowed: true,
    requestBlockReason: "",
    requestWaitSecs: 0,
    requestRetryAt: "",
    requestGrantExpiresAt: "",
    requestActiveKind: "",
    requestActiveTarget: "",
    requestBlockMessage: "",
    childCount: 0,
    activeCount: 0,
    children: [],
    appUsageToday: [],
    activeAppLimits: [],
    activeWebRulesCount: 0,
    requestableGames: [],
    remoteEnabled: false,
    remoteViewing: false,
    remoteGuardianName: "",
    focusActive: false,
    focusReason: "",
    focusPauseBudget: false,
    timeBankMins: 0,
    anyLocked: false,
    localAiPublished: false,
    localAiWanted: false,
    phoneCanApprove: false,
    readsPin: false,
    localAi: defaultLocalAi(),
    errorMessage: ""
  };
}

function defaultLocalAi() {
  return {
    enabled: false,
    host: "",
    dns: "",
    revision: 0,
    preferredHarness: "auto",
    ompAutoApprove: false,
    models: []
  };
}

function parseLocalAiSummary(raw) {
  var out = defaultLocalAi();
  if (!raw || typeof raw !== "object") return out;
  out.enabled = raw.enabled === true;
  out.host = sanitizePlainText(raw.host || "", 64);
  out.dns = sanitizePlainText(raw.dns || "", 253);
  out.revision = clampNonNegInt(raw.revision, 0);
  var h = sanitizePlainText(raw.preferred_harness || "auto", 16).toLowerCase();
  out.preferredHarness = (h === "pi" || h === "omp") ? h : "auto";
  out.ompAutoApprove = raw.omp_auto_approve === true;
  if (Array.isArray(raw.models)) {
    for (var i = 0; i < raw.models.length && out.models.length < 16; i++) {
      var m = raw.models[i];
      if (!m || typeof m !== "object") continue;
      var recipe = sanitizePlainText(m.recipe || "", 128);
      if (!recipe) continue;
      var name = sanitizePlainText(m.name || recipe, 96);
      var unit = sanitizePlainText(m.unit || "inactive", 24);
      out.models.push({
        recipe: recipe,
        name: name,
        vendor: sanitizePlainText(m.vendor || "", 48),
        unit: unit,
        active: unit === "active",
        ctx: m.ctx ? clampNonNegInt(m.ctx, 0) : 0
      });
    }
  }
  return out;
}

// What `vesperctl ai host` says about sharing this computer's model with the family.
function parseLocalAiHost(text) {
  var out = { problem: "", needsOperator: false };
  try {
    var o = JSON.parse(text).outcome;
    out.problem = sanitizePlainText(o.problem || "", 300);
    out.needsOperator = o.needs_operator === true;
  } catch (e) {}
  return out;
}

function clampNonNegInt(value, fallback) {
  var n = Number(value);
  if (!isFinite(n) || n < 0) return fallback;
  return Math.floor(n);
}

// Seconds, or -1 when there is no limit.
function secsOrNone(value) {
  return value === null || value === undefined ? -1 : clampNonNegInt(value, -1);
}

function mixColors(from, to, share) {
  return Qt.rgba(from.r + (to.r - from.r) * share, from.g + (to.g - from.g) * share, from.b + (to.b - from.b) * share, 1);
}

function luminance(color) {
  var part = [color.r, color.g, color.b].map(function (v) { return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); });
  return 0.2126 * part[0] + 0.7152 * part[1] + 0.0722 * part[2];
}

function contrast(a, b) {
  var x = luminance(a), y = luminance(b);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

// `color` at `strength` on the first surface. If its contrast isn't 3 to 1 on all of them, only its lightness changes, the way
// the theme's text differs from the surface, so a warning keeps its hue.
function readable(color, strength, text, surfaces) {
  var wanted = mixColors(surfaces[0], color, strength), end = luminance(text) < luminance(surfaces[0]) ? 0 : 1;
  for (var step = 0; step < 40; step++) {
    var tried = step === 0 ? wanted : Qt.hsla(Math.max(0, wanted.hslHue), wanted.hslSaturation, wanted.hslLightness + (end - wanted.hslLightness) * step / 40, 1);
    if (surfaces.every(function (surface) { return contrast(tried, surface) >= 3; })) return tried;
  }
  return text;
}

function objectOr(value, fallback) {
  return value && typeof value === "object" ? value : fallback;
}

function listOf(value) {
  return Array.isArray(value) ? value : [];
}

// The object in a JSON text, or null when there is none.
function parseObject(text, maxLen) {
  if (typeof text !== "string" || text.length > maxLen) return null;
  try {
    return objectOr(JSON.parse(text), null);
  } catch (e) {
    return null;
  }
}

function isValidRequestId(id) {
  if (typeof id !== "string") return false;
  return /^[A-Za-z0-9_-]{1,64}$/.test(id.trim());
}

function parseRequestEligibility(raw, pendingCount) {
  var why = objectOr(raw, null) || { allowed: clampNonNegInt(pendingCount, 0) === 0, reason: "pending_request" };
  var allowed = why.allowed !== false;
  var text = function(value, maxLen) { return allowed ? "" : sanitizePlainText(value || "", maxLen); };
  return {
    allowed: allowed,
    reason: text(why.reason, 32),
    waitSecs: allowed ? 0 : clampNonNegInt(why.wait_secs, 0),
    retryAt: text(why.retry_at, 48),
    grantExpiresAt: text(why.grant_expires_at, 48),
    activeKind: sanitizePlainText(why.active_kind || "", 32),
    activeTarget: sanitizePlainText(why.active_target || "", 96),
    message: text(why.message, 160)
  };
}

function parseRequestableGames(raw) {
  if (!Array.isArray(raw)) return [];
  var out = [];
  for (var i = 0; i < raw.length && out.length < 32; i++) {
    var g = raw[i];
    if (!g || typeof g !== "object") continue;
    var key = sanitizePlainText(g.app_key || "", 96);
    var lbl = sanitizePlainText(g.label || key, 64);
    if (!key || !lbl) continue;
    out.push({
      appKey: key,
      label: lbl,
      source: sanitizePlainText(g.source || "", 24),
      allowedNow: g.allowed_now === true,
      remainingSecs: secsOrNone(g.remaining_secs)
    });
  }
  return out;
}

function parsePendingRequestList(rawList, childNames) {
  if (!Array.isArray(rawList)) return [];
  var out = [];
  var names = childNames && typeof childNames === "object" ? childNames : {};
  for (var i = 0; i < rawList.length && out.length < 16; i++) {
    var r = rawList[i];
    if (!r || typeof r !== "object") continue;
    var id = typeof r.id === "string" ? r.id.trim() : "";
    if (!isValidRequestId(id)) continue;
    var status = typeof r.status === "string" ? r.status : "pending";
    if (status !== "pending") continue;
    var uname = sanitizePlainText(r.username || "", 64);
    var dname = (uname && names[uname]) ? names[uname] : uname;
    out.push({
      id: id,
      username: uname,
      displayName: sanitizePlainText(dname || uname, 64),
      kind: sanitizePlainText(r.kind || "more_time", 32),
      target: sanitizePlainText(r.target || "", 64),
      requestedMins: clampMinutes(r.requested_mins),
      note: sanitizePlainText(r.note || "", MAX_NOTE_LEN)
    });
  }
  return out;
}

function parseStatusResponse(rawJson) {
  var state = defaultState();
  // No size limit: vesperctl's whole reply is already in memory, and it grows with every child's games and apps.
  if (typeof rawJson !== "string" || rawJson.length === 0) {
    state.errorMessage = "Empty status response";
    return state;
  }

  var parsed;
  try {
    parsed = JSON.parse(rawJson);
  } catch (e) {
    state.errorMessage = "Invalid status JSON";
    return state;
  }

  if (!parsed || typeof parsed !== "object") {
    state.errorMessage = "Malformed status response";
    return state;
  }

  if (parsed.type === "error") {
    state.daemonReachable = true;
    state.errorMessage = sanitizePlainText(parsed.message || "Daemon error", 160);
    return state;
  }

  if (parsed.type !== "ok" || !parsed.data || parsed.data.kind !== "status" || !parsed.data.payload) {
    state.errorMessage = "Unexpected status payload";
    return state;
  }

  state.daemonReachable = true;
  var payload = parsed.data.payload;
  state.daemonVersion = sanitizePlainText(payload.daemon_version || "", 32);
  state.clientVersion = sanitizePlainText(payload.client_version || "", 32);
  state.remoteHub = payload.remote_hub === true;
  state.isAdmin = payload.is_admin === true;
  state.callerIsChild = payload.caller_is_child === true;
  if (isParentView(state)) state.movedTo = sanitizePlainText(payload.moved_to || "", 64);
  // After a move, the children, requests and versions here are old, and nothing here can change them.
  if (state.movedTo !== "") return state;
  state.managed = payload.managed === true;
  state.phoneCanApprove = payload.phone_can_approve === true;
  state.readsPin = payload.reads_pin === true;
  state.localAiPublished = state.isAdmin && !state.callerIsChild && payload.local_ai_published === true;
  state.localAiWanted = state.isAdmin && !state.callerIsChild && payload.local_ai_wanted === true;
  if (state.isAdmin && !state.callerIsChild && payload.release && typeof payload.release === "object") {
    var rel = payload.release;
    var relLatest = sanitizePlainText(rel.latest_version || "", 32);
    var relCurrent = sanitizePlainText(rel.current_version || state.daemonVersion || "", 32);
    var relSource = sanitizePlainText(rel.source || "", 48);
    var relUrl = typeof rel.release_url === "string" ? rel.release_url.trim() : "";
    var semverNewer = relLatest !== "" && (!relCurrent || needsPluginReload(relCurrent, relLatest));
    state.releaseCurrentVersion = relCurrent;
    state.releaseLatestVersion = relLatest;
    state.releaseUpdateAvailable = rel.update_available === true && semverNewer;
    state.releaseSource = relSource;
    state.releaseUrl = isSafeHttpsUrl(relUrl) ? relUrl : "";
    state.releaseHubDeviceName = sanitizePlainText(rel.hub_device_name || "", 64);
    state.releaseFleetChecked = rel.fleet_checked === true;
    var rawOutdated = listOf(rel.outdated_devices);
    var outdated = [];
    for (var oi = 0; oi < rawOutdated.length && outdated.length < 32; oi++) {
      var od = rawOutdated[oi];
      if (!od || typeof od !== "object") continue;
      var odName = sanitizePlainText(od.device_name || od.device_id || "", 64);
      var odVer = sanitizePlainText(od.current_version || "", 32);
      if (!odName) continue;
      outdated.push({
        deviceId: sanitizePlainText(od.device_id || odName, 64),
        deviceName: odName,
        currentVersion: odVer,
        isHub: od.is_hub === true,
        online: od.online !== false,
        platform: sanitizePlainText(od.platform || "linux", 24).toLowerCase(),
        pkgManager: sanitizePlainText(od.pkg_manager || "", 24).toLowerCase(),
        declarative: od.declarative === true,
        canRemoteUpdate: od.can_remote_update === true,
        updating: od.updating === true
      });
    }
    state.releaseOutdatedDevices = outdated;
  }
  var children = listOf(payload.children);
  state.childCount = children.length;

  var totalPending = 0;
  var anyLocked = false;
  var activeCount = 0;
  var kidSummaries = [];
  var childNames = {};
  for (var i = 0; i < children.length && i < 32; i++) {
    var item = children[i];
    if (!item || typeof item !== "object") continue;
    var c = objectOr(item.child, {});
    var acc = objectOr(item.access, {});
    var pend = clampNonNegInt(item.pending_requests, 0);
    totalPending += pend;
    if (acc.lock_reason === "manual_lock") {
      anyLocked = true;
    }
    var isOnline = item.online === true;
    var isAllowed = acc.allowed !== false;
    var isSessionLocked = item.session_locked === true;
    if (isOnline && !isSessionLocked && isAllowed) {
      activeCount += 1;
    }
    var uname = sanitizePlainText(c.username || "", 64);
    var dname = sanitizePlainText(c.display_name || c.username || "", 64);
    if (uname) childNames[uname] = dname || uname;
    if (kidSummaries.length < 16) {
      var kidElig = parseRequestEligibility(item.request_eligibility, pend);
      kidSummaries.push({
        username: uname,
        displayName: dname,
        online: isOnline,
        allowed: isAllowed,
        dailyLimitSecs: secsOrNone(acc.daily_limit_secs),
        remainingSecs: secsOrNone(acc.remaining_secs),
        lockReason: sanitizePlainText(acc.lock_reason || "", 64),
        lockPending: isLockPending(item.lock_devices),
        limitedByWindow: acc.limited_by_window === true,
        windowEndsAt: sanitizePlainText(acc.window_ends_at || "", 32),
        focusActive: Boolean(item.focus_mode && typeof item.focus_mode === "object" && item.focus_mode.active === true),
        pendingRequests: pend,
        requestAllowed: kidElig.allowed,
        requestBlockReason: kidElig.reason,
        requestWaitSecs: kidElig.waitSecs,
        activeAppLimitsCount: Array.isArray(item.active_app_limits) ? item.active_app_limits.length : 0,
        activeWebRulesCount: clampNonNegInt(item.active_web_rules_count, 0),
        requestableGames: parseRequestableGames(item.requestable_games)
      });
    }
  }
  state.pendingRequestItems = parsePendingRequestList(payload.pending_requests, childNames);
  state.pendingRequests = Math.max(totalPending, state.pendingRequestItems.length);
  state.anyLocked = anyLocked;
  state.activeCount = activeCount;
  state.children = kidSummaries;

  var first = objectOr(children[0], null);
  if (!first) return state;
  ["username", "displayName", "online", "allowed", "dailyLimitSecs", "remainingSecs", "lockReason", "limitedByWindow",
    "windowEndsAt", "activeWebRulesCount", "requestableGames"].forEach(function(field) {
    state[field] = kidSummaries[0][field];
  });
  var access = objectOr(first.access, {});
  state.sessionLocked = first.session_locked === true;
  state.idle = first.idle === true;
  state.activeSecsToday = clampNonNegInt(access.active_secs_today, 0);
  state.bonusSecsToday = clampNonNegInt(access.bonus_secs_today, 0);
  state.warningLevel = sanitizePlainText(access.warning_level || "none", 32);
  state.nextAllowed = sanitizePlainText(access.next_allowed || "", 64);
  var firstElig = parseRequestEligibility(first.request_eligibility, first.pending_requests);
  state.requestAllowed = firstElig.allowed;
  state.requestBlockReason = firstElig.reason;
  state.requestWaitSecs = firstElig.waitSecs;
  state.requestRetryAt = firstElig.retryAt;
  state.requestGrantExpiresAt = firstElig.grantExpiresAt;
  state.requestActiveKind = firstElig.activeKind;
  state.requestActiveTarget = firstElig.activeTarget;
  state.requestBlockMessage = firstElig.message;

  var rawApps = listOf(first.app_usage_today);
  var appList = [];
  for (var j = 0; j < rawApps.length && j < 8; j++) {
    var entry = rawApps[j];
    if (!entry || typeof entry !== "object") continue;
    appList.push({
      appKey: sanitizePlainText(entry.app_key || "", 96),
      appLabel: sanitizePlainText(entry.app_label || entry.app_key || "", 64),
      activeSecs: clampNonNegInt(entry.active_secs, 0),
      blockedAttempts: clampNonNegInt(entry.blocked_attempts, 0)
    });
  }
  state.appUsageToday = appList;
  var rawLimits = listOf(first.active_app_limits);
  var limitList = [];
  for (var k = 0; k < rawLimits.length && k < 8; k++) {
    var lim = rawLimits[k];
    if (!lim || typeof lim !== "object") continue;
    limitList.push({
      label: sanitizePlainText(lim.label || lim.match_value || "", 64),
      matchType: sanitizePlainText(lim.match_type || "", 32),
      matchValue: sanitizePlainText(lim.match_value || "", 96),
      action: sanitizePlainText(lim.action || "", 24),
      usedSecsToday: clampNonNegInt(lim.used_secs_today, 0),
      dailyLimitSecs: secsOrNone(lim.daily_limit_secs),
      remainingSecs: secsOrNone(lim.remaining_secs),
      allowedNow: lim.allowed_now !== false,
      reason: sanitizePlainText(lim.reason || "", 120),
      members: sanitizePlainText(Array.isArray(lim.members) ? lim.members.join(", ") : "", 120)
    });
  }
  state.activeAppLimits = limitList;
  state.remoteEnabled = first.remote_enabled === true;
  if (first.active_remote_session && typeof first.active_remote_session === "object") {
    state.remoteViewing = true;
    state.remoteGuardianName = sanitizePlainText(first.active_remote_session.guardian_name || "Guardian", 48);
  }
  if (first.focus_mode && typeof first.focus_mode === "object" && first.focus_mode.active === true) {
    state.focusActive = true;
    state.focusReason = sanitizePlainText(first.focus_mode.reason || "", 48);
    state.focusPauseBudget = first.focus_mode.pause_budget === true;
  }
  state.timeBankMins = clampNonNegInt(first.time_bank_mins, 0);
  state.localAi = parseLocalAiSummary(first.local_ai);

  return state;
}

function parseEventLine(line) {
  if (typeof line !== "string") return null;
  var obj = parseObject(line.trim(), MAX_PAYLOAD_BYTES);
  if (!obj) return null;
  if (typeof obj.event === "string") {
    var reqObj = objectOr(obj.request, null);
    return {
      event: sanitizePlainText(obj.event, 48),
      childUid: clampNonNegInt(obj.child_uid, 0),
      username: sanitizePlainText(obj.username || (reqObj ? reqObj.username : "") || "", 64),
      level: sanitizePlainText(obj.level || "", 32),
      reason: sanitizePlainText(obj.reason || "", 64),
      appKey: sanitizePlainText(obj.app_key || "", 96),
      appLabel: sanitizePlainText(obj.app_label || "", 64),
      remainingSecs: clampNonNegInt(obj.remaining_secs, 0),
      graceSecs: clampNonNegInt(obj.grace_secs, 15),
      logsOut: obj.logs_out === true,
      active: obj.active === true,
      guardianName: sanitizePlainText(obj.guardian_name || "", 48),
      pairCode: sanitizePlainText(obj.code || "", 16),
      hubName: sanitizePlainText(obj.hub_name || "", 64),
      computer: sanitizePlainText(obj.computer || "", 64),
      requestId: reqObj && typeof reqObj.id === "string" ? sanitizePlainText(reqObj.id, 64) : "",
      requestKind: reqObj ? sanitizePlainText(reqObj.kind || "more_time", 32) : "",
      requestTarget: reqObj ? sanitizePlainText(reqObj.target || "", 64) : "",
      requestMins: reqObj ? clampMinutes(reqObj.requested_mins) : 0,
      requestNote: reqObj ? sanitizePlainText(reqObj.note || "", MAX_NOTE_LEN) : "",
      latestVersion: sanitizePlainText(obj.latest_version || "", 32),
      updateAvailable: obj.update_available === true,
      revision: clampNonNegInt(obj.revision, 0),
      message: sanitizePlainText(obj.message || "", MAX_TEXT_LEN)
    };
  }
  return null;
}

// One line from the lock screen's watch: whether the child's desktop is the one on the screen, whether a session
// lock such as Omarchy's own is up, the monitors in Hyprland's layout, those that are on, how many are real, and the
// input devices. Hyprland gives every device a new address when the desktop comes back to the screen.
function parseDesk(line) {
  try {
    // Active, connected connectors, then what Hyprland's monitors, devices and locked calls return, between three tabs.
    var part = line.split(/\t{3,}/), monitors = JSON.parse(part[2]), d = JSON.parse(part[3]);
    var inputs = [].concat(d.mice, d.keyboards, d.touch || [], d.tablets || []).map(function (item) { return item.address; });
    var layout = monitors.map(function (m) { return m.name; });
    return {
      active: part[0] !== "no",
      locked: /"locked":\s*true/.test(part[4]),
      ruleIsNew: /^new/.test(part[5]),
      layout: layout,
      monitors: monitors.filter(function (m) { return m.dpmsStatus !== false; }).map(function (m) { return m.name; }),
      // A software-only output can have any name, but no connected connector.
      real: layout.filter(function (name) { return part[1].split(" ").indexOf(name) >= 0; }).length,
      inputs: inputs,
      mice: d.mice.length > 0,
      keyboards: d.keyboards.length > 0
    };
  } catch (e) {
    return null;
  }
}

// Whether the desktop, a monitor or an input device is there now and wasn't before.
function deskGained(was, now) {
  var isNew = function (kind) { return now[kind].some(function (x) { return was[kind].indexOf(x) < 0; }); };
  return !was || !was.active || isNew("monitors") || isNew("inputs");
}

function parseOverlayPayload(payloadJson) {
  var result = {
    mode: "status",
    reason: "",
    appKey: "",
    appLabel: "",
    targetUser: "",
    message: "",
    pairCode: "",
    hubName: "",
    graceSecs: 0,
    logsOut: false,
    enforced: false,
    onlyIfClosed: false
  };
  var parsed = parseObject(payloadJson, MAX_PAYLOAD_BYTES);
  if (!parsed) return result;

  var allowedModes = { status: true, lock: true, pin: true, request: true, app_blocked: true, pair_request: true };
  if (typeof parsed.mode === "string" && allowedModes[parsed.mode]) {
    result.mode = parsed.mode;
  }
  result.reason = sanitizePlainText(parsed.reason || "", 64);
  result.appKey = sanitizePlainText(parsed.appKey || "", 96);
  result.appLabel = sanitizePlainText(parsed.appLabel || "", 64);
  result.targetUser = sanitizePlainText(parsed.targetUser || "", 64);
  result.message = sanitizePlainText(parsed.message || "", MAX_TEXT_LEN);
  result.pairCode = sanitizePlainText(parsed.pairCode || "", 16);
  result.hubName = sanitizePlainText(parsed.hubName || "", 64);
  result.graceSecs = Math.min(300, clampNonNegInt(parsed.graceSecs, 0));
  result.logsOut = parsed.logsOut === true;
  result.enforced = parsed.enforced === true;
  result.onlyIfClosed = parsed.onlyIfClosed === true;
  return result;
}

function formatDurationCompact(secs) {
  if (typeof secs !== "number" || !isFinite(secs) || secs < 0) return "";
  var totalMins = Math.ceil(secs / 60);
  if (totalMins <= 0) return "0m";
  var hours = Math.floor(totalMins / 60);
  var mins = totalMins % 60;
  if (hours > 0) {
    return hours + "h " + (mins < 10 ? "0" + mins : String(mins)) + "m";
  }
  return mins + "m";
}

function progressFraction(activeSecs, dailyLimitSecs, bonusSecs) {
  if (typeof dailyLimitSecs !== "number" || dailyLimitSecs <= 0) return 0;
  var totalBudget = dailyLimitSecs + (typeof bonusSecs === "number" && bonusSecs > 0 ? bonusSecs : 0);
  if (totalBudget <= 0) return 0;
  var ratio = Math.max(0, Number(activeSecs) || 0) / totalBudget;
  return Math.max(0, Math.min(1, ratio));
}

function isUnlimitedDaytime(stateOrKid) {
  return Boolean(stateOrKid && typeof stateOrKid.dailyLimitSecs === "number" && stateOrKid.dailyLimitSecs < 0);
}

function kidBarRemainingLabel(state) {
  if (!state || !state.daemonReachable || !state.managed) return "";
  if (!state.allowed) return "0m";
  if (isUnlimitedDaytime(state)) {
    if (state.limitedByWindow && state.remainingSecs >= 0 && (state.remainingSecs <= 7200 || state.warningLevel !== "none")) {
      return formatDurationCompact(state.remainingSecs);
    }
    return "";
  }
  return state.remainingSecs >= 0 ? formatDurationCompact(state.remainingSecs) : "";
}

function canRequestGeneralTime(state) {
  if (!state || !state.daemonReachable || !state.managed) return false;
  if (state.allowed && isUnlimitedDaytime(state) && !state.limitedByWindow) return false;
  return true;
}

function isRequestBlocked(state) {
  if (!state || !state.daemonReachable || !state.managed) return false;
  if (isParentView(state)) return false;
  return state.requestAllowed === false || state.pendingRequests > 0;
}

// Why the child can't ask right now, in the plugin's language. Empty when they can.
function requestBlockHint(state, strings) {
  if (!isRequestBlocked(state)) return "";
  var message = state.requestBlockMessage || "";
  if (state.requestBlockReason === "approved_cooldown") {
    if (state.requestWaitSecs > 0) {
      return strings.t(state.requestRetryAt !== "" ? "request.cooldownWait" : "request.cooldownScreenTime")
        .arg(formatDurationCompact(state.requestWaitSecs));
    }
    return message || strings.t("request.cooldownGeneric");
  }
  var pending = state.requestBlockReason === "pending_request" || (state.requestBlockReason === "" && state.pendingRequests > 0);
  return pending || message === "" ? strings.t("request.pendingNotice") : message;
}

function generalRequestKind(state) {
  if (!state) return "more-time";
  if ((!state.allowed && state.lockReason === "outside_allowed_hours") || (isUnlimitedDaytime(state) && state.limitedByWindow)) {
    return "downtime-bypass";
  }
  return "more-time";
}

var TARGET_PREFIXES = {
  category: "category:",
  steam_app_id: "steam:",
  flatpak: "flatpak:",
  desktop_id: "desktop:",
  android_package: "android:",
  apple_bundle_id: "ios:",
  binary: "bin:"
};

function appLimitTargetKey(lim) {
  if (!lim || typeof lim !== "object") return "";
  var mt = String(lim.matchType || lim.match_type || "").toLowerCase();
  var mv = String(lim.matchValue || lim.match_value || "").trim();
  if (!mv || !TARGET_PREFIXES.hasOwnProperty(mt)) return mv;
  if (mt === "category") mv = mv.toLowerCase();
  var missing = mv.indexOf(TARGET_PREFIXES[mt]) !== 0;
  if (mt === "binary") mv = mv.toLowerCase();
  if (missing && mt === "desktop_id") mv = mv.replace(/\.desktop$/i, "");
  return missing ? TARGET_PREFIXES[mt] + mv : mv;
}

function titleCaseToken(str) {
  return String(str || "")
    .split(/[-_\s]+/)
    .filter(function(p) { return p.length > 0; })
    .map(function(p) { return p.charAt(0).toUpperCase() + p.slice(1); })
    .join(" ");
}

// The label a list of apps gives a target (low: in lower case), or "".
function listedLabel(list, low, labelField) {
  var found = (Array.isArray(list) ? list : []).find(function(app) {
    return app && String(app.appKey || "").toLowerCase() === low && app[labelField];
  });
  return found ? found[labelField] : "";
}

function formatAppTarget(raw, state) {
  var t = sanitizePlainText(raw || "", 96);
  if (!t) return "";
  var low = t.toLowerCase();
  if (state && typeof state === "object") {
    var label = listedLabel(state.requestableGames, low, "label") || listedLabel(state.appUsageToday, low, "appLabel");
    var kids = listOf(state.children);
    for (var i = 0; i < kids.length && !label; i++) {
      label = listedLabel(kids[i] && kids[i].requestableGames, low, "label");
    }
    if (label) return label;
  }
  var prefix = low.slice(0, low.indexOf(":") + 1);
  var name = t.slice(prefix.length).trim();
  if (prefix === "category:") {
    var cat = low.slice(prefix.length).trim();
    if (cat === "games") return "All Games";
    if (cat === "fun-time") return "Fun time";
    if (cat === "chat") return "Chat & Social Apps";
    if (cat === "browsers") return "Web Browsers";
    if (cat === "terminals") return "Terminals";
    return cat ? titleCaseToken(cat) : "Apps";
  }
  if (prefix === "steam:") return "Steam Game #" + name;
  if (prefix === "bin:") return titleCaseToken(name);
  if (prefix === "desktop:") name = name.replace(/\.desktop$/i, "");
  if (["flatpak:", "desktop:", "android:", "ios:"].indexOf(prefix) !== -1) {
    return titleCaseToken(name.split(".").pop() || name);
  }
  return t;
}

function isUrgentState(state) {
  if (!state || !state.daemonReachable || !state.managed) return false;
  if (!state.allowed) return true;
  return state.warningLevel === "five_min" || state.warningLevel === "one_min";
}

function isWarningState(state) {
  if (!state || !state.daemonReachable || !state.managed) return false;
  return state.warningLevel === "fifteen_min" || isUrgentState(state);
}

function isParentView(state) {
  return Boolean(state && state.isAdmin && !state.callerIsChild);
}

// The text vesperd sends with a lockout.
function lockMessage(state) {
  var next = state.nextAllowed;
  if (state.lockReason === "daily_limit_reached") return "Daily screen time limit reached." + (next ? " Next allowed at " + next + "." : "");
  if (state.lockReason === "outside_allowed_hours") return "Screen time is paused for downtime" + (next ? " until " + next : "") + ".";
  if (state.lockReason === "manual_lock") return "Account is locked by a parent.";
  if (state.lockReason === "disabled") return "Account access is currently disabled.";
  return "";
}

function emptyUpdateSummary() {
  return {
    visible: false,
    actionable: false,
    targetVersion: "",
    localVersion: "",
    localBehind: false,
    fleetOutdated: [],
    updatableDevices: [],
    updatingDevices: [],
    manualDevices: [],
    canUpdateNow: false,
    updateCount: 0,
    anyUpdating: false,
    totalBehindCount: 0,
    titleText: "",
    summaryLine: "",
    detailLine: "",
    tooltipText: "",
    actionLabel: "Update Now",
    notificationTitle: "",
    notificationBody: "",
    signature: ""
  };
}

function firstValidSemver(candidates) {
  for (var i = 0; i < candidates.length; i++) {
    var c = typeof candidates[i] === "string" ? candidates[i].trim() : "";
    if (c && parseSemverParts(c)) return c;
  }
  return "";
}

function updateDeviceDisplayName(dev, remoteHub) {
  if (!dev) return "Machine";
  if (dev.isHub && !remoteHub) return "This PC";
  return dev.deviceName || (dev.isHub ? "Hub" : "Machine");
}

function updateDeviceReasonTag(dev) {
  if (!dev) return "";
  if (dev.updating) return "updating";
  if (dev.declarative) return dev.pkgManager === "docker" ? "Docker" : "NixOS";
  if (dev.platform && dev.platform !== "linux") return "updates in app";
  if (dev.online === false) return "offline";
  if (!dev.canRemoteUpdate) return "needs a full system update";
  return "";
}

function formatUpdateDeviceEntry(dev, remoteHub) {
  var name = updateDeviceDisplayName(dev, remoteHub);
  var facts = [dev.currentVersion ? "v" + dev.currentVersion : "", updateDeviceReasonTag(dev)].filter(Boolean).join(", ");
  return facts ? name + " (" + facts + ")" : name;
}

function buildUpdateSummary(state, loadedPluginVersion, diskPluginVersion) {
  var out = emptyUpdateSummary();
  if (!state || !state.daemonReachable || !isParentView(state)) return out;

  var remoteHub = state.remoteHub === true;
  var localVersion = remoteHub
    ? firstValidSemver([diskPluginVersion, state.clientVersion, loadedPluginVersion])
    : firstValidSemver([state.daemonVersion, diskPluginVersion, loadedPluginVersion]);

  var targetVersion = firstValidSemver([state.releaseLatestVersion]);
  var daemonSemver = firstValidSemver([state.daemonVersion]);
  // The Hub may run a newer version than its last release check found, and its children are behind that.
  if (daemonSemver && (!targetVersion || needsPluginReload(targetVersion, daemonSemver))) {
    targetVersion = daemonSemver;
  }
  if (!targetVersion) return out;

  var localBehind = remoteHub && needsPluginReload(localVersion, targetVersion);
  var fleet = [];
  if (state.releaseFleetChecked === true) {
    fleet = listOf(state.releaseOutdatedDevices).filter(function(d) {
      return d && typeof d === "object" && (!parseSemverParts(d.currentVersion) || needsPluginReload(d.currentVersion, targetVersion));
    });
  } else if (state.releaseUpdateAvailable === true) {
    var hubCur = firstValidSemver([state.releaseCurrentVersion, state.daemonVersion]);
    if (!hubCur || needsPluginReload(hubCur, targetVersion)) {
      fleet = [{
        deviceId: "hub",
        deviceName: state.releaseHubDeviceName || (remoteHub ? "Hub" : "This PC"),
        currentVersion: hubCur,
        isHub: true,
        online: true,
        platform: "linux",
        pkgManager: "",
        declarative: false,
        canRemoteUpdate: true,
        updating: false
      }];
    }
  }
  var behindCount = (localBehind ? 1 : 0) + fleet.length;
  if (behindCount === 0) return out;

  var updatable = fleet.filter(function(d) { return !d.updating && d.canRemoteUpdate; });
  var manual = fleet.filter(function(d) { return !d.updating && !d.canRemoteUpdate; });
  out.visible = true;
  out.targetVersion = targetVersion;
  out.localVersion = localVersion;
  out.localBehind = localBehind;
  out.fleetOutdated = fleet;
  out.updatableDevices = updatable;
  out.updatingDevices = fleet.filter(function(d) { return d.updating; });
  out.manualDevices = manual;
  // This PC updates its own Vesper package; the Hub queues the same for the others.
  out.updateCount = (localBehind ? 1 : 0) + updatable.length;
  out.canUpdateNow = out.actionable = out.updateCount > 0;
  out.anyUpdating = out.updatingDevices.length > 0;
  out.totalBehindCount = behindCount;
  if (out.updateCount > 1) out.actionLabel = "Update " + out.updateCount + " PCs";

  var available = " (v" + targetVersion + " available)";
  var thisPcIsCurrent = remoteHub && !localBehind && localVersion !== "" ? "This PC is up to date (v" + localVersion + ")." : "";
  if (behindCount > 1) {
    out.titleText = "Vesper v" + targetVersion + " \u00b7 " + behindCount + " machines behind";
    out.tooltipText = "Vesper: " + behindCount + " machines behind" + available;
    out.summaryLine = "Behind: " + (localBehind ? ["This PC (v" + localVersion + ")"] : [])
      .concat(fleet.map(function(d) { return formatUpdateDeviceEntry(d, remoteHub); })).join(", ") + ".";
    var notes = [thisPcIsCurrent];
    if (out.canUpdateNow && (localBehind || manual.length > 0)) {
      notes.push("Update Now updates " + (localBehind ? ["This PC"] : [])
        .concat(updatable.map(function(d) { return updateDeviceDisplayName(d, remoteHub); })).join(", ") + ".");
    }
    if (localBehind) notes.push("Only Vesper is updated.");
    if (!out.canUpdateNow) {
      var tags = manual.map(updateDeviceReasonTag);
      if (tags.indexOf("NixOS") !== -1) notes.push("NixOS hosts update via system config.");
      if (tags.indexOf("Docker") !== -1) notes.push("Update the Hub with Docker, on its server.");
    }
    out.detailLine = notes.filter(Boolean).join(" ");
  } else if (localBehind) {
    out.titleText = "This PC behind \u00b7 v" + targetVersion;
    out.tooltipText = "Vesper: This PC on v" + localVersion + available;
    out.summaryLine = "This PC is on v" + localVersion + ". Update Now updates only Vesper.";
    if (daemonSemver && !needsPluginReload(daemonSemver, targetVersion)) {
      out.detailLine = (state.releaseHubDeviceName || "Hub") + " is up to date (v" + daemonSemver + ").";
    }
  } else {
    var only = fleet[0];
    var name = updateDeviceDisplayName(only, remoteHub);
    var version = "v" + (only.currentVersion || "?");
    var tag = updateDeviceReasonTag(only);
    out.detailLine = thisPcIsCurrent;
    if (tag === "updating") {
      out.titleText = "Updating " + name + " \u00b7 v" + targetVersion;
      out.tooltipText = "Vesper: Updating " + name + " to v" + targetVersion;
      out.summaryLine = name + " (" + version + ") is updating now.";
    } else {
      out.titleText = only.isHub && !remoteHub ? "Vesper v" + targetVersion + " available" : name + " behind \u00b7 v" + targetVersion;
      out.tooltipText = "Vesper: " + name + " on " + version + (tag === "offline" ? " (offline)" : available);
      out.summaryLine = name + " is on " + version + ({
        "NixOS": " \u2014 NixOS updates via config.",
        "Docker": ". Update it with Docker, on its server.",
        "needs a full system update": ". It needs one full system update, from Details. After that, Update Now works.",
        "": " \u00b7 signed update via " + (state.releaseSource || "pkg.deusvult.dev") + "."
      }[tag] || " (" + tag + ").");
    }
  }
  out.notificationTitle = out.titleText;
  out.notificationBody = [out.summaryLine, out.detailLine].filter(Boolean).join(" ");
  out.signature = targetVersion + "|" + (localBehind ? ["self:" + localVersion] : []).concat(fleet.map(function(d) {
    return d.deviceId + ":" + d.currentVersion + ":" + (d.canRemoteUpdate ? "1" : "0");
  })).join(",");
  return out;
}

function hasUpstreamUpdate(state, loadedPluginVersion, diskPluginVersion) {
  return buildUpdateSummary(state, loadedPluginVersion, diskPluginVersion).visible;
}

function parentBarActive(state, loadedPluginVersion, diskPluginVersion) {
  if (!state) return false;
  var summary = buildUpdateSummary(state, loadedPluginVersion, diskPluginVersion);
  return !state.daemonReachable || (state.pendingRequests > 0) || summary.actionable;
}

function parseSemverParts(v) {
  if (typeof v !== "string") return null;
  var cleaned = v.trim().replace(/^v/i, "").split("-")[0];
  var m = /^(\d+)\.(\d+)\.(\d+)$/.exec(cleaned);
  if (!m) return null;
  return [Number(m[1]), Number(m[2]), Number(m[3])];
}

function needsPluginReload(loadedVersion, daemonVersion) {
  var loaded = parseSemverParts(loadedVersion);
  var daemon = parseSemverParts(daemonVersion);
  if (!loaded || !daemon) return false;
  for (var i = 0; i < 3; i++) {
    if (daemon[i] > loaded[i]) return true;
    if (daemon[i] < loaded[i]) return false;
  }
  return false;
}

function parseManifestVersion(rawJson) {
  var parsed = parseObject(rawJson, 65536);
  return parsed && typeof parsed.version === "string" ? sanitizePlainText(parsed.version, 32) : "";
}

function pluginUpdateState(loadedVersion, diskVersion, daemonVersion, remoteHub, clientVersion) {
  var loaded = parseSemverParts(loadedVersion);
  if (!loaded) return "none";
  var disk = parseSemverParts(diskVersion);
  var localPeer = remoteHub === true ? clientVersion : daemonVersion;
  var peer = parseSemverParts(localPeer);
  if (disk) {
    if (needsPluginReload(loadedVersion, diskVersion)) return "reload_shell";
    if (peer && needsPluginReload(loadedVersion, localPeer)) return "update_plugin";
    return "none";
  }
  if (peer && needsPluginReload(loadedVersion, localPeer)) return "reload_shell";
  return "none";
}

// One line from vesperd about the PIN box.
function parsePinBox(line) {
  var out = { state: "unavailable", digits: 0, done: false, error: "", again: false };
  var parsed = parseObject(line, MAX_PAYLOAD_BYTES);
  if (!parsed) return out;
  if (parsed.type === "error") {
    out.error = sanitizePlainText(parsed.message, 160) || "Unable to verify PIN";
    out.again = parsed.code === "invalid_pin" || parsed.code === "rate_limited";
    return out;
  }
  var data = objectOr(parsed.data, {});
  out.done = data.kind === "pin_unlocked";
  var entry = objectOr(data.payload, {});
  if (data.kind === "pin_entry" && ["reading", "letter", "escape", "waited"].indexOf(entry.state) >= 0) out.state = entry.state;
  out.digits = Math.min(32, clampNonNegInt(entry.digits, 0));
  return out;
}

function validatePinInput(pin) {
  if (typeof pin !== "string") return false;
  var trimmed = pin.trim();
  if (trimmed.length < 4 || trimmed.length > 32) return false;
  if (/[\x00-\x1F\x7F\s]/.test(trimmed)) return false;
  return true;
}

function clampMinutes(mins) {
  var n = Math.round(Number(mins) || 0);
  if (n < 1) return 15;
  if (n > 240) return 240;
  return n;
}

function extractBarSettings(barConfig, pluginId) {
  if (!barConfig || typeof barConfig !== "object" || !barConfig.layout || typeof barConfig.layout !== "object") {
    return ({});
  }
  var sections = ["left", "centerBegin", "center", "centerEnd", "right", "tray"];
  for (var i = 0; i < sections.length; i++) {
    var list = barConfig.layout[sections[i]];
    if (!Array.isArray(list)) continue;
    for (var j = 0; j < list.length; j++) {
      var entry = list[j];
      if (entry && typeof entry === "object" && String(entry.id || "") === pluginId) {
        return entry;
      }
    }
  }
  return ({});
}

function isSafeHttpsUrl(value) {
  if (typeof value !== "string") return false;
  var trimmed = value.trim();
  if (trimmed.length < 10 || trimmed.length > 256) return false;
  if (trimmed.indexOf("https://") !== 0) return false;
  if (/[\x00-\x1F\x7F\s"'<>`\\]/.test(trimmed)) return false;
  return true;
}

function defaultSetupState() {
  return {
    loaded: false,
    ownerClaimed: false,
    ownerUsername: "",
    ownerDisplayName: "",
    ownerTailscaleLogin: "",
    pinConfigured: false,
    childCount: 0,
    tailscaleInstalled: false,
    tailscaleRunning: false,
    serveActive: false,
    servePort: 8443,
    serveUrl: "",
    dnsName: "",
    lanEnabled: false,
    pamInstalled: false,
    pairEligible: false,
    pairCode: "",
    pairChallengeHub: "",
    pairExpiresSecs: 0,
    pairSearching: false,
    pairHub: "",
    errorMessage: ""
  };
}

function parseSetupResponse(rawJson) {
  var st = defaultSetupState();
  var parsed = parseObject(rawJson, 65536);
  if (!parsed) return st;
  if (parsed.type === "error") {
    st.errorMessage = sanitizePlainText(parsed.message || "Setup error", 160);
    return st;
  }
  if (parsed.type !== "ok" || !parsed.data || parsed.data.kind !== "setup_status" || !parsed.data.payload) {
    return st;
  }
  var p = parsed.data.payload;
  var ts = objectOr(p.tailscale, {});
  var owner = objectOr(p.owner, null);
  st.loaded = true;
  if (owner && owner.username) {
    st.ownerClaimed = true;
    st.ownerUsername = sanitizePlainText(owner.username || "", 64);
    st.ownerDisplayName = sanitizePlainText(owner.display_name || owner.username || "", 64);
    st.ownerTailscaleLogin = sanitizePlainText(owner.tailscale_login || "", 120);
  }
  st.pinConfigured = p.pin_configured === true;
  st.childCount = clampNonNegInt(p.child_count, 0);
  st.tailscaleInstalled = ts.installed === true;
  st.tailscaleRunning = ts.running === true;
  st.serveActive = ts.serve_active === true;
  st.servePort = clampNonNegInt(ts.serve_port, 8443) || 8443;
  var url = typeof ts.serve_url === "string" ? ts.serve_url.trim() : "";
  st.serveUrl = isSafeHttpsUrl(url) ? url : "";
  st.dnsName = sanitizePlainText(ts.dns_name || "", 120);
  var webAcc = objectOr(p.web_access, {});
  st.lanEnabled = webAcc.lan_enabled === true;
  var pam = objectOr(p.pam, {});
  st.pamInstalled = pam.installed === true;
  var pc = objectOr(p.pair_code, null);
  if (pc && pc.eligible === true) {
    st.pairEligible = true;
    st.pairSearching = pc.searching === true;
    // "study-pc (Home Wi-Fi)": the same Hub may be listed once for each way to reach it.
    st.pairHub = sanitizePlainText(String((Array.isArray(pc.discovered_hubs) && pc.discovered_hubs[0]) || "").replace(/ \([^()]*\)$/, ""), 64);
    if (typeof pc.code === "string" && pc.code.length > 0) {
      st.pairCode = sanitizePlainText(pc.code, 16);
      st.pairExpiresSecs = clampNonNegInt(pc.expires_in_secs, 0);
    }
    if (typeof pc.challenge_hub_name === "string" && pc.challenge_hub_name.length > 0) {
      st.pairChallengeHub = sanitizePlainText(pc.challenge_hub_name, 64);
    }
  }
  return st;
}
