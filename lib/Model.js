.pragma library

var MAX_TEXT_LEN = 240;
var MAX_NOTE_LEN = 160;
var MAX_PAYLOAD_BYTES = 16384;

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

function isValidCommand(value) {
  if (typeof value !== "string") return false;
  var trimmed = value.trim();
  if (trimmed.length === 0 || trimmed.length > 256) return false;
  if (/[\x00-\x1F\x7F\s;&|`$<>'"]/.test(trimmed)) return false;
  return true;
}

function isValidSocketPath(value) {
  if (typeof value !== "string") return false;
  var trimmed = value.trim();
  if (trimmed.length === 0 || trimmed.length > 256) return false;
  if (trimmed.charAt(0) !== "/") return false;
  if (/[\x00-\x1F\x7F]/.test(trimmed)) return false;
  if (trimmed.indexOf("..") !== -1) return false;
  return true;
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

function clampNonNegInt(value, fallback) {
  var n = Number(value);
  if (!isFinite(n) || n < 0) return fallback;
  return Math.floor(n);
}

function isValidRequestId(id) {
  if (typeof id !== "string") return false;
  return /^[A-Za-z0-9_-]{1,64}$/.test(id.trim());
}

function parseRequestEligibility(raw, pendingCount) {
  if (raw && typeof raw === "object") {
    var allowed = raw.allowed !== false;
    var reason = sanitizePlainText(raw.reason || "", 32);
    return {
      allowed: allowed,
      reason: allowed ? "" : reason,
      waitSecs: allowed ? 0 : clampNonNegInt(raw.wait_secs, 0),
      retryAt: allowed ? "" : sanitizePlainText(raw.retry_at || "", 48),
      grantExpiresAt: allowed ? "" : sanitizePlainText(raw.grant_expires_at || "", 48),
      activeKind: sanitizePlainText(raw.active_kind || "", 32),
      activeTarget: sanitizePlainText(raw.active_target || "", 96),
      message: allowed ? "" : sanitizePlainText(raw.message || "", 160)
    };
  }
  var pend = clampNonNegInt(pendingCount, 0);
  if (pend > 0) {
    return {
      allowed: false,
      reason: "pending_request",
      waitSecs: 0,
      retryAt: "",
      grantExpiresAt: "",
      activeKind: "",
      activeTarget: "",
      message: ""
    };
  }
  return {
    allowed: true,
    reason: "",
    waitSecs: 0,
    retryAt: "",
    grantExpiresAt: "",
    activeKind: "",
    activeTarget: "",
    message: ""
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
      remainingSecs: g.remaining_secs === null || g.remaining_secs === undefined ? -1 : clampNonNegInt(g.remaining_secs, -1)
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

function parseRequestsResponse(rawJson, children) {
  if (typeof rawJson !== "string" || rawJson.length === 0 || rawJson.length > 65536) return [];
  var parsed;
  try {
    parsed = JSON.parse(rawJson);
  } catch (e) {
    return [];
  }
  if (!parsed || parsed.type !== "ok" || !parsed.data || parsed.data.kind !== "requests" || !parsed.data.payload) {
    return [];
  }
  var names = {};
  if (Array.isArray(children)) {
    for (var i = 0; i < children.length; i++) {
      var c = children[i];
      if (c && c.username) names[c.username] = c.displayName || c.username;
    }
  }
  return parsePendingRequestList(parsed.data.payload.requests, names);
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
  state.managed = payload.managed === true;
  state.isAdmin = payload.is_admin === true;
  state.callerIsChild = payload.caller_is_child === true;
  state.localAiPublished = state.isAdmin && !state.callerIsChild && payload.local_ai_published === true;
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
    var rawOutdated = Array.isArray(rel.outdated_devices) ? rel.outdated_devices : [];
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
  var children = Array.isArray(payload.children) ? payload.children : [];
  state.childCount = children.length;

  var totalPending = 0;
  var anyLocked = false;
  var activeCount = 0;
  var kidSummaries = [];
  var childNames = {};
  for (var i = 0; i < children.length && i < 32; i++) {
    var item = children[i];
    if (!item || typeof item !== "object") continue;
    var c = item.child && typeof item.child === "object" ? item.child : {};
    var acc = item.access && typeof item.access === "object" ? item.access : {};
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
        dailyLimitSecs: acc.daily_limit_secs === null || acc.daily_limit_secs === undefined ? -1 : clampNonNegInt(acc.daily_limit_secs, -1),
        remainingSecs: acc.remaining_secs === null || acc.remaining_secs === undefined ? -1 : clampNonNegInt(acc.remaining_secs, -1),
        lockReason: sanitizePlainText(acc.lock_reason || "", 64),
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

  if (!children[0]) {
    return state;
  }

  var first = children[0];
  var child = first && first.child ? first.child : {};
  var access = first && first.access ? first.access : {};

  state.username = sanitizePlainText(child.username || "", 64);
  state.displayName = sanitizePlainText(child.display_name || child.username || "", 64);
  state.online = first.online === true;
  state.sessionLocked = first.session_locked === true;
  state.idle = first.idle === true;
  state.allowed = access.allowed !== false;
  state.activeSecsToday = clampNonNegInt(access.active_secs_today, 0);
  state.dailyLimitSecs = access.daily_limit_secs === null || access.daily_limit_secs === undefined
    ? -1 : clampNonNegInt(access.daily_limit_secs, -1);
  state.bonusSecsToday = clampNonNegInt(access.bonus_secs_today, 0);
  state.remainingSecs = access.remaining_secs === null || access.remaining_secs === undefined
    ? -1 : clampNonNegInt(access.remaining_secs, -1);
  state.warningLevel = sanitizePlainText(access.warning_level || "none", 32);
  state.lockReason = sanitizePlainText(access.lock_reason || "", 64);
  state.nextAllowed = sanitizePlainText(access.next_allowed || "", 64);
  state.limitedByWindow = access.limited_by_window === true;
  state.windowEndsAt = sanitizePlainText(access.window_ends_at || "", 32);
  var firstElig = parseRequestEligibility(first.request_eligibility, first.pending_requests);
  state.requestAllowed = firstElig.allowed;
  state.requestBlockReason = firstElig.reason;
  state.requestWaitSecs = firstElig.waitSecs;
  state.requestRetryAt = firstElig.retryAt;
  state.requestGrantExpiresAt = firstElig.grantExpiresAt;
  state.requestActiveKind = firstElig.activeKind;
  state.requestActiveTarget = firstElig.activeTarget;
  state.requestBlockMessage = firstElig.message;

  var rawApps = Array.isArray(first.app_usage_today) ? first.app_usage_today : [];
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
  var rawLimits = Array.isArray(first.active_app_limits) ? first.active_app_limits : [];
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
      dailyLimitSecs: lim.daily_limit_secs === null || lim.daily_limit_secs === undefined ? -1 : clampNonNegInt(lim.daily_limit_secs, -1),
      remainingSecs: lim.remaining_secs === null || lim.remaining_secs === undefined ? -1 : clampNonNegInt(lim.remaining_secs, -1),
      allowedNow: lim.allowed_now !== false,
      reason: sanitizePlainText(lim.reason || "", 120)
    });
  }
  state.activeAppLimits = limitList;
  state.activeWebRulesCount = clampNonNegInt(first.active_web_rules_count, 0);
  state.requestableGames = parseRequestableGames(first.requestable_games);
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
  var trimmed = line.trim();
  if (trimmed.length === 0 || trimmed.length > MAX_PAYLOAD_BYTES) return null;
  var obj;
  try {
    obj = JSON.parse(trimmed);
  } catch (e) {
    return null;
  }
  if (!obj || typeof obj !== "object") return null;
  if (typeof obj.event === "string") {
    var reqObj = obj.request && typeof obj.request === "object" ? obj.request : null;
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
      active: obj.active === true,
      guardianName: sanitizePlainText(obj.guardian_name || "", 48),
      pairCode: sanitizePlainText(obj.code || "", 16),
      hubName: sanitizePlainText(obj.hub_name || "", 64),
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
    enforced: false
  };
  if (typeof payloadJson !== "string" || payloadJson.length === 0 || payloadJson.length > MAX_PAYLOAD_BYTES) {
    return result;
  }
  var parsed;
  try {
    parsed = JSON.parse(payloadJson);
  } catch (e) {
    return result;
  }
  if (!parsed || typeof parsed !== "object") return result;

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
  result.enforced = parsed.enforced === true;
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

function requestBlockHintSpec(state) {
  if (!isRequestBlocked(state)) return { key: "", arg: "", fallback: "" };
  if (state.requestBlockReason === "pending_request" || (state.requestBlockReason === "" && state.pendingRequests > 0)) {
    return { key: "request.pendingNotice", arg: "", fallback: state.requestBlockMessage || "" };
  }
  if (state.requestBlockReason === "approved_cooldown") {
    if (state.requestWaitSecs > 0) {
      var waitLbl = formatDurationCompact(state.requestWaitSecs);
      return {
        key: state.requestRetryAt !== "" ? "request.cooldownWait" : "request.cooldownScreenTime",
        arg: waitLbl,
        fallback: state.requestBlockMessage || ""
      };
    }
    return {
      key: state.requestBlockMessage !== "" ? "" : "request.cooldownGeneric",
      arg: "",
      fallback: state.requestBlockMessage || ""
    };
  }
  return {
    key: state.requestBlockMessage !== "" ? "" : "request.pendingNotice",
    arg: "",
    fallback: state.requestBlockMessage || ""
  };
}

function generalRequestKind(state) {
  if (!state) return "more-time";
  if ((!state.allowed && state.lockReason === "outside_allowed_hours") || (isUnlimitedDaytime(state) && state.limitedByWindow)) {
    return "downtime-bypass";
  }
  return "more-time";
}

function appLimitTargetKey(lim) {
  if (!lim || typeof lim !== "object") return "";
  var mt = String(lim.matchType || lim.match_type || "").toLowerCase();
  var mv = String(lim.matchValue || lim.match_value || "").trim();
  if (!mv) return "";
  if (mt === "category") return mv.toLowerCase().indexOf("category:") === 0 ? mv.toLowerCase() : "category:" + mv.toLowerCase();
  if (mt === "steam_app_id") return mv.indexOf("steam:") === 0 ? mv : "steam:" + mv;
  if (mt === "flatpak") return mv.indexOf("flatpak:") === 0 ? mv : "flatpak:" + mv;
  if (mt === "desktop_id") return mv.indexOf("desktop:") === 0 ? mv : "desktop:" + mv.replace(/\.desktop$/i, "");
  if (mt === "android_package") return mv.indexOf("android:") === 0 ? mv : "android:" + mv;
  if (mt === "apple_bundle_id") return mv.indexOf("ios:") === 0 ? mv : "ios:" + mv;
  if (mt === "binary") return mv.indexOf("bin:") === 0 ? mv.toLowerCase() : "bin:" + mv.toLowerCase();
  return mv;
}

function titleCaseToken(str) {
  return String(str || "")
    .split(/[-_\s]+/)
    .filter(function(p) { return p.length > 0; })
    .map(function(p) { return p.charAt(0).toUpperCase() + p.slice(1); })
    .join(" ");
}

function formatAppTarget(raw, state) {
  var t = sanitizePlainText(raw || "", 96);
  if (!t) return "";
  var low = t.toLowerCase();
  if (state && typeof state === "object") {
    var ownGames = Array.isArray(state.requestableGames) ? state.requestableGames : [];
    for (var i = 0; i < ownGames.length; i++) {
      if (ownGames[i] && String(ownGames[i].appKey || "").toLowerCase() === low && ownGames[i].label) {
        return ownGames[i].label;
      }
    }
    var ownApps = Array.isArray(state.appUsageToday) ? state.appUsageToday : [];
    for (var j = 0; j < ownApps.length; j++) {
      if (ownApps[j] && String(ownApps[j].appKey || "").toLowerCase() === low && ownApps[j].appLabel) {
        return ownApps[j].appLabel;
      }
    }
    var kids = Array.isArray(state.children) ? state.children : [];
    for (var k = 0; k < kids.length; k++) {
      var kg = kids[k] && Array.isArray(kids[k].requestableGames) ? kids[k].requestableGames : [];
      for (var m = 0; m < kg.length; m++) {
        if (kg[m] && String(kg[m].appKey || "").toLowerCase() === low && kg[m].label) {
          return kg[m].label;
        }
      }
    }
  }
  if (low.indexOf("category:") === 0) {
    var cat = low.slice(9).trim();
    if (cat === "games") return "All Games";
    if (cat === "chat") return "Chat & Social Apps";
    if (cat === "browsers") return "Web Browsers";
    if (cat === "terminals") return "Terminals";
    return cat ? titleCaseToken(cat) : "Apps";
  }
  if (low.indexOf("flatpak:") === 0) {
    var fp = t.slice(8).trim();
    var parts = fp.split(".");
    var tail = parts[parts.length - 1] || fp;
    return titleCaseToken(tail);
  }
  if (low.indexOf("bin:") === 0) {
    return titleCaseToken(t.slice(4).trim());
  }
  if (low.indexOf("desktop:") === 0) {
    var dt = t.slice(8).trim().replace(/\.desktop$/i, "");
    var dParts = dt.split(".");
    return titleCaseToken(dParts[dParts.length - 1] || dt);
  }
  if (low.indexOf("android:") === 0 || low.indexOf("ios:") === 0) {
    var bundle = t.slice(t.indexOf(":") + 1).trim();
    return titleCaseToken(bundle.split(".").pop() || bundle);
  }
  if (low.indexOf("steam:") === 0) {
    return "Steam Game #" + t.slice(6).trim();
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
  if (dev.declarative) return "NixOS";
  if (dev.platform && dev.platform !== "linux") return "updates in app";
  if (dev.online === false) return "offline";
  if (!dev.canRemoteUpdate) return "needs a full system update";
  return "";
}

function formatUpdateDeviceEntry(dev, remoteHub) {
  var name = updateDeviceDisplayName(dev, remoteHub);
  var ver = dev.currentVersion ? ("v" + dev.currentVersion) : "";
  var tag = updateDeviceReasonTag(dev);
  if (ver && tag) return name + " (" + ver + ", " + tag + ")";
  if (ver) return name + " (" + ver + ")";
  if (tag) return name + " (" + tag + ")";
  return name;
}

function buildUpdateSummary(state, loadedPluginVersion, diskPluginVersion) {
  var empty = emptyUpdateSummary();
  if (!state || !state.daemonReachable || !isParentView(state)) return empty;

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
  if (!targetVersion) return empty;
  var rawFleet = Array.isArray(state.releaseOutdatedDevices) ? state.releaseOutdatedDevices : [];

  var localBehind = remoteHub && localVersion !== "" && needsPluginReload(localVersion, targetVersion);

  var fleetOutdated = [];
  if (state.releaseFleetChecked === true) {
    for (var i = 0; i < rawFleet.length; i++) {
      var d = rawFleet[i];
      if (!d || typeof d !== "object") continue;
      if (d.currentVersion && parseSemverParts(d.currentVersion) && !needsPluginReload(d.currentVersion, targetVersion)) {
        continue;
      }
      fleetOutdated.push(d);
    }
  } else if (state.releaseUpdateAvailable === true) {
    var hubCur = firstValidSemver([state.releaseCurrentVersion, state.daemonVersion]);
    if (!hubCur || needsPluginReload(hubCur, targetVersion)) {
      fleetOutdated.push({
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
      });
    }
  }

  var updatableDevices = [];
  var updatingDevices = [];
  var manualDevices = [];
  for (var j = 0; j < fleetOutdated.length; j++) {
    var fd = fleetOutdated[j];
    if (fd.updating) {
      updatingDevices.push(fd);
    } else if (fd.canRemoteUpdate) {
      updatableDevices.push(fd);
    } else {
      manualDevices.push(fd);
    }
  }

  var totalBehindCount = (localBehind ? 1 : 0) + fleetOutdated.length;
  if (totalBehindCount === 0) return empty;

  // This PC updates its own Vesper package; the Hub queues the same for the others.
  var updateCount = (localBehind ? 1 : 0) + updatableDevices.length;
  var canUpdateNow = updateCount > 0;
  var anyUpdating = updatingDevices.length > 0;
  var sourceLabel = state.releaseSource || "pkg.deusvult.dev";
  var hubLabel = state.releaseHubDeviceName || "Hub";

  var titleText = "";
  var summaryLine = "";
  var detailLine = "";
  var tooltipText = "";

  if (totalBehindCount === 1 && localBehind) {
    titleText = "This PC behind \u00b7 v" + targetVersion;
    summaryLine = "This PC is on v" + localVersion + ". Update Now updates only Vesper and asks for your password.";
    if (daemonSemver && !needsPluginReload(daemonSemver, targetVersion)) {
      detailLine = hubLabel + " is up to date (v" + daemonSemver + ").";
    }
    tooltipText = "Vesper: This PC on v" + localVersion + " (v" + targetVersion + " available)";
  } else if (totalBehindCount === 1 && fleetOutdated.length === 1) {
    var only = fleetOutdated[0];
    var onlyName = updateDeviceDisplayName(only, remoteHub);
    var onlyVer = only.currentVersion || "?";
    if (only.updating) {
      titleText = "Updating " + onlyName + " \u00b7 v" + targetVersion;
      summaryLine = onlyName + " (v" + onlyVer + ") is updating now.";
      tooltipText = "Vesper: Updating " + onlyName + " to v" + targetVersion;
    } else {
      titleText = (only.isHub && !remoteHub)
        ? ("Vesper v" + targetVersion + " available")
        : (onlyName + " behind \u00b7 v" + targetVersion);
      if (only.declarative) {
        summaryLine = onlyName + " is on v" + onlyVer + " \u2014 NixOS updates via config.";
        tooltipText = "Vesper: " + onlyName + " on v" + onlyVer + " (v" + targetVersion + " available)";
      } else if (only.platform && only.platform !== "linux") {
        summaryLine = onlyName + " is on v" + onlyVer + " (updates in app).";
        tooltipText = "Vesper: " + onlyName + " on v" + onlyVer + " (v" + targetVersion + " available)";
      } else if (only.online === false) {
        summaryLine = onlyName + " is on v" + onlyVer + " (offline).";
        tooltipText = "Vesper: " + onlyName + " on v" + onlyVer + " (offline)";
      } else if (!only.canRemoteUpdate) {
        summaryLine = onlyName + " is on v" + onlyVer + ". It needs one full system update, from Details. After that, Update Now works.";
        tooltipText = "Vesper: " + onlyName + " on v" + onlyVer + " (v" + targetVersion + " available)";
      } else {
        summaryLine = onlyName + " is on v" + onlyVer + " \u00b7 signed update via " + sourceLabel + ".";
        tooltipText = "Vesper: " + onlyName + " on v" + onlyVer + " (v" + targetVersion + " available)";
      }
    }
    if (remoteHub && localVersion !== "") {
      detailLine = "This PC is up to date (v" + localVersion + ").";
    }
  } else {
    titleText = "Vesper v" + targetVersion + " \u00b7 " + totalBehindCount + " machines behind";
    var chips = [];
    if (localBehind) chips.push("This PC (v" + localVersion + ")");
    for (var k = 0; k < fleetOutdated.length; k++) {
      chips.push(formatUpdateDeviceEntry(fleetOutdated[k], remoteHub));
    }
    summaryLine = "Behind: " + chips.join(", ") + ".";

    var notes = [];
    if (remoteHub && !localBehind && localVersion !== "") {
      notes.push("This PC is up to date (v" + localVersion + ").");
    }
    if (canUpdateNow && (localBehind || manualDevices.length > 0)) {
      var upNames = localBehind ? ["This PC"] : [];
      for (var u = 0; u < updatableDevices.length; u++) {
        upNames.push(updateDeviceDisplayName(updatableDevices[u], remoteHub));
      }
      notes.push("Update Now updates " + upNames.join(", ") + ".");
    }
    if (localBehind) {
      notes.push("Only Vesper is updated. This PC asks for your password.");
    }
    if (!canUpdateNow && manualDevices.length > 0) {
      var anyNix = false;
      for (var m = 0; m < manualDevices.length; m++) {
        if (manualDevices[m].declarative) { anyNix = true; break; }
      }
      if (anyNix) notes.push("NixOS hosts update via system config.");
    }
    detailLine = notes.join(" ");
    tooltipText = "Vesper: " + totalBehindCount + " machines behind (v" + targetVersion + " available)";
  }

  var actionLabel = updateCount > 1
    ? ("Update " + updateCount + " PCs")
    : "Update Now";
  var notificationBody = detailLine ? (summaryLine + " " + detailLine) : summaryLine;
  var sigIds = [];
  if (localBehind) sigIds.push("self:" + localVersion);
  for (var s = 0; s < fleetOutdated.length; s++) {
    sigIds.push(fleetOutdated[s].deviceId + ":" + fleetOutdated[s].currentVersion + ":" + (fleetOutdated[s].canRemoteUpdate ? "1" : "0"));
  }

  return {
    visible: true,
    actionable: canUpdateNow,
    targetVersion: targetVersion,
    localVersion: localVersion,
    localBehind: localBehind,
    fleetOutdated: fleetOutdated,
    updatableDevices: updatableDevices,
    updatingDevices: updatingDevices,
    manualDevices: manualDevices,
    canUpdateNow: canUpdateNow,
    updateCount: updateCount,
    anyUpdating: anyUpdating,
    totalBehindCount: totalBehindCount,
    titleText: titleText,
    summaryLine: summaryLine,
    detailLine: detailLine,
    tooltipText: tooltipText,
    actionLabel: actionLabel,
    notificationTitle: titleText,
    notificationBody: notificationBody,
    signature: targetVersion + "|" + sigIds.join(",")
  };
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
  if (typeof rawJson !== "string" || rawJson.length === 0 || rawJson.length > 65536) {
    return "";
  }
  try {
    var parsed = JSON.parse(rawJson);
    if (!parsed || typeof parsed !== "object" || typeof parsed.version !== "string") return "";
    return sanitizePlainText(parsed.version, 32);
  } catch (e) {
    return "";
  }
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
    errorMessage: ""
  };
}

function parseSetupResponse(rawJson) {
  var st = defaultSetupState();
  if (typeof rawJson !== "string" || rawJson.length === 0 || rawJson.length > 65536) {
    return st;
  }
  var parsed;
  try {
    parsed = JSON.parse(rawJson);
  } catch (e) {
    return st;
  }
  if (!parsed || typeof parsed !== "object") return st;
  if (parsed.type === "error") {
    st.errorMessage = sanitizePlainText(parsed.message || "Setup error", 160);
    return st;
  }
  if (parsed.type !== "ok" || !parsed.data || parsed.data.kind !== "setup_status" || !parsed.data.payload) {
    return st;
  }
  var p = parsed.data.payload;
  var ts = p.tailscale && typeof p.tailscale === "object" ? p.tailscale : {};
  var owner = p.owner && typeof p.owner === "object" ? p.owner : null;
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
  var webAcc = p.web_access && typeof p.web_access === "object" ? p.web_access : {};
  st.lanEnabled = webAcc.lan_enabled === true;
  var pam = p.pam && typeof p.pam === "object" ? p.pam : {};
  st.pamInstalled = pam.installed === true;
  var pc = p.pair_code && typeof p.pair_code === "object" ? p.pair_code : null;
  if (pc && pc.eligible === true) {
    st.pairEligible = true;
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
