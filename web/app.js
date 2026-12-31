(() => {
  "use strict";

  const SCHEDULE_PRESETS = [
    { id: "open_daytime", label: "Open Daytime (Bedtime Only)", wd: null, we: null, wdStart: "07:00", wdEnd: "20:30", weStart: "07:30", weEnd: "21:30", enforceHours: true },
    { id: "younger", label: "Younger (1h / 2h)", wd: 60, we: 120, wdStart: "07:00", wdEnd: "19:30", weStart: "07:30", weEnd: "20:00", enforceHours: true },
    { id: "balanced", label: "Balanced (2h / 3h)", wd: 120, we: 180, wdStart: "07:00", wdEnd: "20:30", weStart: "07:30", weEnd: "21:30", enforceHours: true },
    { id: "teen", label: "Teen (3h / 4h)", wd: 180, we: 240, wdStart: "07:00", wdEnd: "22:00", weStart: "08:00", weEnd: "23:00", enforceHours: true },
    { id: "unlimited", label: "No Limits (24/7)", wd: null, we: null, wdStart: "00:00", wdEnd: "23:59", weStart: "00:00", weEnd: "23:59", enforceHours: false },
  ];

  const DNS_PROVIDERS = [
    { id: "network", label: "Router / Network DNS", sub: "Use existing DNS (UDM, Pi-hole)", ip: null, host: null },
    { id: "cloudflare", label: "Cloudflare Family", sub: "1.1.1.3 · Malware + Adult", ip: "1.1.1.3", host: "family.cloudflare-dns.com" },
    { id: "opendns", label: "OpenDNS Family", sub: "208.67.222.123 · Safe", ip: "208.67.222.123", host: "doh.familyshield.opendns.com" },
    { id: "quad9", label: "Quad9", sub: "9.9.9.9 · Malware", ip: "9.9.9.9", host: "dns.quad9.net" },
    { id: "custom", label: "Custom DNS", sub: "Specific IP / DoT Host", ip: "", host: "" },
  ];

  // What the limits search finds besides the apps on the kids' devices. A site group limits each of its sites.
  const SITE_GROUPS = [
    { label: "Social media sites", domains: ["instagram.com", "tiktok.com", "snapchat.com", "x.com", "reddit.com", "facebook.com", "threads.net"] },
    { label: "Video sites", domains: ["youtube.com", "twitch.tv", "tiktok.com"] },
    { label: "Game sites", domains: ["roblox.com", "poki.com", "crazygames.com"] },
  ];
  const KNOWN_SITES = [
    ["YouTube", "youtube.com"], ["TikTok", "tiktok.com"], ["Instagram", "instagram.com"], ["Snapchat", "snapchat.com"], ["Reddit", "reddit.com"],
    ["X (Twitter)", "x.com"], ["Facebook", "facebook.com"], ["Twitch", "twitch.tv"], ["Netflix", "netflix.com"], ["Discord website", "discord.com"],
    ["Roblox website", "roblox.com"], ["Poki", "poki.com"], ["CrazyGames", "crazygames.com"], ["Pinterest", "pinterest.com"],
  ];
  const KNOWN_APPS = [
    ["Minecraft", "flatpak", "com.mojang.Minecraft", "games"], ["Prism Launcher (Minecraft)", "flatpak", "org.prismlauncher.PrismLauncher", "games"],
    ["Minecraft on tablets", "android_package", "com.mojang.minecraftpe", "games"], ["Sober (Roblox)", "flatpak", "org.vinegarhq.Sober", "games"],
    ["Roblox on tablets", "android_package", "com.roblox.client", "games"], ["Stardew Valley", "steam_app_id", "413150", "games"],
    ["Terraria", "steam_app_id", "105600", "games"], ["Among Us", "steam_app_id", "945360", "games"], ["Geometry Dash", "steam_app_id", "322170", "games"],
    ["Garry's Mod", "steam_app_id", "4000", "games"], ["Counter-Strike 2", "steam_app_id", "730", "games"],
    ["Discord", "flatpak", "com.discordapp.Discord", "chat"], ["Discord on tablets", "android_package", "com.discord", "chat"],
    ["YouTube app on tablets", "android_package", "com.google.android.youtube", null],
  ];

  const DAY_BITS = [
    [1 << 0, "Monday"], [1 << 1, "Tuesday"], [1 << 2, "Wednesday"],
    [1 << 3, "Thursday"], [1 << 4, "Friday"], [1 << 5, "Saturday"], [1 << 6, "Sunday"],
  ];

  const INSTALL_CMD = "curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash";

  const AUDIT_CATEGORIES = [
    { id: "all", label: "All" },
    { id: "time", label: "Time" },
    { id: "apps", label: "Apps" },
    { id: "web", label: "Web" },
    { id: "security", label: "Security" },
    { id: "system", label: "System" },
  ];

  // Actions not listed are shown as their own words: app_blocked is "App Blocked".
  const AUDIT_ACTION_LABELS = {
    grant_added: "Extra Time Granted",
    request_created: "Time Requested",
    request_synced: "Time Requested",
    request_rate_limited: "Request Rate-Limited",
    child_locked: "Account Locked",
    child_unlocked: "Account Unlocked",
    family_paused: "Household Paused",
    family_resumed: "Household Resumed",
    focus_window_added: "Focus Schedule Added",
    focus_window_removed: "Focus Schedule Removed",
    holiday_override_updated: "No School Toggled",
    time_bank_adjusted: "Time Bank Updated",
    login_denied: "Login Blocked",
    web_policy_updated: "Web Filter Updated",
    web_rule_updated: "Website Rule Updated",
    fun_time_updated: "Fun Time Updated",
    bedtime_logout_updated: "Bedtime Log-Out Changed",
    bedtime_logged_out: "Logged Out at Bedtime",
    logged_out_no_lock_screen: "Logged Out: No Lock Screen",
    lingering_stopped: "Background Services Stopped",
    bedtime_no_login_updated: "Bedtime Sign-In Changed",
    web_rule_removed: "Website Rule Removed",
    website_time_incomplete: "Website Time Incomplete",
    pin_unlock_granted: "Parent PIN Unlock",
    pin_unlock_failed: "Failed Parent PIN",
    web_pin_login: "Console PIN Login",
    web_pin_failed: "Failed Console PIN",
    parent_pin_updated: "Parent PIN Changed",
    remote_session_started: "Gliff Assist Started",
    remote_session_ended: "Gliff Assist Ended",
    remote_key_added: "Gliff Key Added",
    remote_key_removed: "Gliff Key Removed",
    remote_enabled: "Gliff Access Enabled",
    remote_disabled: "Gliff Access Disabled",
    owner_claimed: "Owner Configured",
    co_guardian_added: "Co-Guardian Added",
    co_guardian_removed: "Co-Guardian Removed",
    hub_sync_token_rotated: "Sync Token Rotated",
    maint_job_queued: "Maintenance Queued",
    maint_job_sent_now: "Update Sent Without Waiting",
    maint_job_succeeded: "Maintenance Completed",
    maint_job_failed: "Maintenance Failed",
    auto_update_policy_updated: "Auto-Update Updated",
    tailscale_serve_configured: "Tailscale Enabled",
    tailscale_serve_disabled: "Tailscale Disabled",
    web_lan_enabled: "Home Wi-Fi Enabled",
    web_lan_disabled: "Home Wi-Fi Disabled",
    hub_pairing_prepared: "Pairing Prepared",
    spoke_paired: "Computer Paired",
    spoke_unpaired: "Computer Unpaired",
    sync_device_removed: "Computer Removed",
    child_added: "Child Enrolled",
    config_exported: "Backup Exported",
    config_imported: "Backup Restored",
    guardian_token_created: "Parent's Computer Signed In",
    guardian_token_revoked: "Parent's Computer Signed Out",
    sign_in_allowed: "Sign-In Allowed",
    sign_in_refused: "Sign-In Refused",
    hub_snapshot_restored: "Hub Restored / Migrated",
    spoke_redirect_set: "Spoke Migration Started",
    spoke_redirect_cleared: "Spoke Migration Cleared",
    spoke_hub_migrated: "Spoke Moved to New Hub",
    notifications_updated: "Alerts Updated",
  };

  function classifyAuditAction(action) {
    const a = String(action || "").toLowerCase();
    if (a === "app_blocked" || a.startsWith("app_rule")) return "apps";
    if (a.startsWith("web_policy") || a.startsWith("web_rule")) return "web";
    if (
      a.startsWith("pin_unlock") || a.startsWith("web_pin") || a === "parent_pin_updated" ||
      a.startsWith("remote_") || a.startsWith("owner_") || a.startsWith("co_guardian") ||
      a === "hub_sync_token_rotated" || a.startsWith("guardian_token_") || a === "hub_snapshot_restored"
    ) return "security";
    if (
      a.startsWith("grant_") || a.startsWith("request_") || a === "schedule_updated" ||
      a === "child_locked" || a === "child_unlocked" || a.startsWith("family_") ||
      a.startsWith("focus_") || a.startsWith("holiday_") || a.startsWith("time_bank") ||
      a === "login_denied"
    ) return "time";
    return "system";
  }

  function formatAuditAction(action) {
    if (AUDIT_ACTION_LABELS[action]) return AUDIT_ACTION_LABELS[action];
    return String(action || "Event").replace(/_/g, " ").replace(/\b\w/g, (c) => c.toUpperCase());
  }

  function formatAuditActor(actor) {
    const raw = String(actor || "").trim();
    if (!raw) return "";
    if (raw.startsWith("tailscale:")) {
      const login = raw.slice("tailscale:".length);
      return login.includes("@") ? login.split("@")[0] : login;
    }
    return raw;
  }

  function fmtAuditTime(iso) {
    if (!iso) return "";
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return "";
    const now = new Date();
    const sameDay = d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate();
    const t = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
    if (sameDay) return t;
    const day = d.toLocaleDateString([], { month: "short", day: "numeric" });
    return `${day} · ${t}`;
  }

  function auditMatchesKid(entry, username, displayName) {
    if (!username) return true;
    const u = username.toLowerCase();
    const dn = String(displayName || "").toLowerCase();
    const actor = String(entry.actor || "").toLowerCase();
    const details = String(entry.details || "").toLowerCase();
    if (actor === u || (dn && actor === dn)) return true;
    const esc = u.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    if (new RegExp(`(^|[^a-z0-9_])${esc}([^a-z0-9_]|$)`).test(details)) return true;
    return false;
  }

  const state = {
    tab: "overview",
    overview: null,
    selectedKid: "",
    activityKid: "",
    activityAppsVisible: 15,
    enrollPreset: "balanced",
    reportCache: {},
    installedApps: null,
    loadingApps: false,
    showExactApp: false,
    exactApp: null, // An app typed by its exact ID, shown as a search result.
    limitSearch: "",
    editingLimit: "",
    savingLimit: false,
    rulesAllKids: false,
    showAddFocusWin: false,
    unsaved: false, // Rules or Setup fields changed since the page was last drawn.
    hoursDraft: null, // The daily schedule as typed and not saved yet, for one child.
    showCopyRules: false,
    editingFocusWinId: "",
    showAddComputer: false,
    secondHub: false,
    showAddAccount: false,
    kidMoreMenu: "",
    auditCategory: "all",
    auditVisibleCount: 20,
    webActivityView: "domains",
    webActivitySearch: "",
    expandedWebDomain: "",
    pendingRoute: "",
    confirmRemoveKid: "",
    confirmRemoveDevice: "",
    confirmRotateToken: false,
    confirmRebootDevice: "",
    confirmSendNow: "",
    expandedMaintJob: "",
    focusPickerKid: "",
    focusPauseBudget: true,
    appGrantPickerKid: "",
    bankPickerKid: "",
    connectingDeviceId: "",
    connectingKids: [],
    openSections: {},
    showManualPairing: false,
    hubPairing: null,
    tabletPairing: null,
    tabletName: "kids-tablet",
    tabletKid: "",
    createdGuardianToken: null,
    pairingMachineName: "kids-pc",
    pairingKidName: "",
    overviewRequests: 0,
    signedOutAfter: 0, // Replies to this request and older ones must not reopen the console.
    overviewShown: 0, // Number of the request that state.overview came from.
    liveStream: null,
    sseConnected: false,
    sseDisconnectedOnce: false,
    loadedVersion: "",
    reloadingForVersion: false,
    busyTailscale: false,
    showPhoneGuide: false,
    toastTimer: null,
  };

  function el(tag, attrs, ...children) {
    const node = document.createElement(tag);
    if (tag === "form" || tag === "input") {
      for (const [k, v] of [["autocomplete", "off"], ["data-1p-ignore", "true"], ["data-lpignore", "true"], ["data-bwignore", "true"], ["data-form-type", "other"]]) {
        node.setAttribute(k, v);
      }
    }
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) {
        if (k === "class") node.className = v;
        else if (k === "onClick") node.addEventListener("click", v);
        else if (k === "onSubmit") node.addEventListener("submit", v);
        else if (k === "onChange") node.addEventListener("change", v);
        else if (k === "disabled") node.disabled = Boolean(v);
        else if (v !== undefined && v !== null) node.setAttribute(k, String(v));
      }
    }
    for (const child of children) {
      if (child !== null && child !== undefined && child !== false) {
        node.appendChild(typeof child === "string" ? document.createTextNode(child) : child);
      }
    }
    return node;
  }

  const clear = (n) => { while (n.firstChild) n.removeChild(n.firstChild); };
  function mountKeepScroll(root, nodes) {
    const sx = window.scrollX, sy = window.scrollY;
    root.replaceChildren(...nodes.filter(Boolean));
    state.unsaved = false;
    if (sx !== 0 || sy !== 0) window.scrollTo(sx, sy);
  }
  const enc = encodeURIComponent;
  const btn = (label, cls, onClick, extra) => el("button", { class: cls ? `btn ${cls}` : "btn", type: "button", onClick, ...extra }, label);
  const submitBtn = (label, cls, extra) => el("button", { class: cls ? `btn ${cls}` : "btn", type: "submit", ...extra }, label);
  // A button that asks first. state[key] holds the value being confirmed until it is cancelled or done.
  const confirmBtn = (key, value, label, cls, confirmLabel, onConfirm, style = "gap:4px;") => state[key] === value
    ? el("div", { class: "btn-row", style },
        btn(confirmLabel, "danger sm", onConfirm),
        btn("Cancel", "sm", () => { state[key] = ""; renderCurrentTab(); })
      )
    : btn(label, cls, () => { state[key] = value; renderCurrentTab(); });
  const field = (label, input) => el("label", { class: "field" }, label, input);
  const makePill = (kind, text) => el("span", { class: kind ? `pill ${kind}` : "pill" }, el("i"), text);
  const makeEyebrow = (lead, rest) => el("div", { class: "eyebrow caps" }, el("b", null, lead), rest ? ` · ${rest}` : "");
  const codeLine = (text, copyToast, btnLabel = "Copy", cls = "") => el("div", { class: `code-line${cls ? ` ${cls}` : ""}` },
    el("code", null, text), btn(btnLabel, "sm", () => copyText(text, copyToast))
  );
  const semverParts = (v) => {
    const m = typeof v === "string" ? /^v?(\d+)\.(\d+)\.(\d+)/i.exec(v.trim()) : null;
    return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
  };
  const semverNewer = (cand, cur) => {
    const a = semverParts(cand), b = semverParts(cur);
    if (!a || !b) return false;
    for (let i = 0; i < 3; i++) {
      if (a[i] !== b[i]) return a[i] > b[i];
    }
    return false;
  };
  // The version machines should be on: the latest release, or the Hub's own when the release check is older.
  const targetVersion = () => {
    const latest = state.overview.maint?.release?.latest_version, hubVer = state.overview.version || "";
    return semverNewer(latest, hubVer) ? latest : hubVer;
  };
  // The Hub refuses app-only updates on apt/dnf machines running Vesper 0.17.1 or older.
  const needsFullUpdateFirst = (release, d) => {
    const info = (release?.outdated_devices || []).find((x) => x.device_id === d.device_id);
    return Boolean(info && info.online && (info.platform || "linux") === "linux" && !info.declarative && !info.can_remote_update);
  };
  const isDockerHost = (d) => d.pkg_manager === "docker";
  const DOCKER_UPDATE_COMMAND = "docker compose pull && docker compose up -d --wait";
  const isDeclarativeHost = (d) => isDockerHost(d) || d.pkg_manager === "nixos" || (d.distro || "").toLowerCase() === "nixos";
  // Beside a Hub in Docker, "Update Now" would read as if it updated the Hub.
  const updateLabel = (ready) => (state.overview.maint?.devices || []).some((d) => d.is_local && isDockerHost(d)) ? `Update ${ready[0].device_name}` : "Update Now";
  const isMobileHost = (d) => (d.platform && d.platform !== "linux") || d.pkg_manager === "apk" || d.pkg_manager === "appstore";
  const isSelfManagedHost = (d) => isDeclarativeHost(d) || isMobileHost(d);
  const installedVersion = (d) => (d.is_local ? state.overview.version : (state.overview.sync?.devices || []).find((x) => x.device_id === d.device_id)?.version) || "";
  const isOutdated = (d) => !isSelfManagedHost(d) && semverNewer(targetVersion(), installedVersion(d));
  const canUpdateNow = (d) => d.online && !d.active_job_id && isOutdated(d) && !needsFullUpdateFirst(state.overview.maint?.release, d);
  // `vesperctl console-url` adds ?pc=<version> when a parent PC opens a remote Hub's console. The Hub
  // can't update that PC, so the button opens vesper://update, which vesper-console handles there.
  const thisPcUpdateCard = (rerender) => {
    const pcVersion = new URLSearchParams(window.location.search).get("pc");
    const target = targetVersion();
    if (state.pcUpdateStarted) {
      return el("div", { class: "card hotp" },
        makeEyebrow("This PC", "Vesper update started"),
        el("div", { class: "kid-sub", style: "margin-top:4px;" }, "Enter your password when this PC asks. A notification tells you when Vesper is updated. Then close this window and open Vesper again.")
      );
    }
    if (!semverNewer(target, pcVersion)) return null;
    return el("div", { class: "card hotp" },
      el("div", { class: "card-head", style: "margin-bottom:0;align-items:center;flex-wrap:wrap;" },
        el("div", { style: "min-width:0;flex:1 1 260px;" },
          makeEyebrow("This PC", `v${target} available`),
          el("div", { class: "row-title", style: "margin-top:4px;" }, `This PC is on Vesper v${semverParts(pcVersion).join(".")}`),
          el("div", { class: "kid-sub" }, "Updates only Vesper on this PC and asks for your password.")
        ),
        btn("Update This PC", "hot sm", () => {
          state.pcUpdateStarted = true;
          // Drop the old version from the address, so a reload doesn't offer the same update again.
          try { history.replaceState(null, "", window.location.pathname + window.location.hash); } catch (_) {}
          window.location.href = "vesper://update";
          rerender();
        })
      )
    );
  };
  const cardHead = (eyebrowLead, eyebrowRest, title, sub, pill, monoSub) => el("div", { class: "card-head" },
    el("div", null,
      makeEyebrow(eyebrowLead, eyebrowRest),
      el("div", { class: "kid-name" }, title),
      sub ? el("div", { class: monoSub ? "kid-sub mono" : "kid-sub" }, sub) : null
    ),
    pill || null
  );
  const pinInputEl = (placeholder) => el("input", {
    type: "text", class: "pin-mask", inputmode: "numeric", spellcheck: "false",
    autocapitalize: "off", autocorrect: "off", minlength: "6", maxlength: "32", placeholder, required: "true",
  });

  function makeCheckbox(checked, text) {
    const input = el("input", { type: "checkbox" });
    input.checked = Boolean(checked);
    const row = el("label", { class: "check-row" }, input, el("i"), text);
    return { input, row };
  }

  function fmtSecs(secs) {
    if (secs === null || secs === undefined) return "Unlimited";
    const m = Math.ceil(Number(secs) / 60);
    if (m <= 0) return "0m";
    const h = Math.floor(m / 60);
    return h > 0 ? `${h}h ${String(m % 60).padStart(2, "0")}m` : `${m}m`;
  }

  function initials(name) {
    const clean = (name || "?").trim();
    const parts = clean.split(/\s+/).filter(Boolean);
    return parts.length >= 2 ? (parts[0][0] + parts[1][0]).toUpperCase() : clean.slice(0, 2).toUpperCase();
  }

  function showToast(msg, undo) {
    const t = document.getElementById("toast");
    t.replaceChildren(msg, ...(undo ? [" ", el("button", { class: "inline-link", type: "button", onClick: () => { showToast("Undoing…"); undo(); } }, "Undo")] : []));
    t.setAttribute("aria-hidden", "false");
    t.classList.add("visible");
    clearTimeout(state.toastTimer);
    state.toastTimer = setTimeout(() => { t.classList.remove("visible"); t.setAttribute("aria-hidden", "true"); }, undo ? 8000 : 3000);
  }

  function isEditingForm() {
    const tag = (document.activeElement && document.activeElement.tagName || "").toUpperCase();
    return state.unsaved || tag === "INPUT" || tag === "SELECT" || tag === "TEXTAREA";
  }

  async function copyText(text, label) {
    try { await navigator.clipboard.writeText(text); showToast(label || "Copied to clipboard"); }
    catch (_) { showToast("Select and copy manually"); }
  }

  // Remote Screen Assist: the computer a child is using now, if it isn't a tablet.
  function remotePcInUse(username) {
    return (remoteAccess(username)?.computers || []).find((pc) => pc.in_use);
  }

  function remoteAccess(username) { return (state.overview.remote?.children || []).find((c) => c.username === username); }

  // Gliff needs a computer, and a page can't tell whether this one has it.
  const onTouchDevice = () => window.matchMedia("(pointer: coarse)").matches;

  // vesper-console opens the link. It asks first, because any page could open it.
  function viewBtn(label, cls, username) {
    return btn(label, cls, () => {
      showToast(`Choose View in the notification. If none appears, run: vesperctl remote view ${username}`);
      window.location.href = `vesper://view/${username}`;
    }, { title: `See and control ${username}'s screen` });
  }

  async function api(method, path, body) {
    const opts = { method, headers: {} };
    if (method !== "GET" && method !== "HEAD") {
      opts.headers["X-Vesper-Requested-With"] = "fetch";
    }
    if (body !== undefined) {
      opts.headers["Content-Type"] = "application/json";
      opts.body = JSON.stringify(body);
    } else if (method === "POST" || method === "PUT" || method === "PATCH") {
      opts.headers["Content-Type"] = "application/json";
    }
    const res = await fetch(path, opts);
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      const err = new Error(data.error || `HTTP ${res.status}`);
      err.status = res.status;
      err.authRequired = Boolean(data.auth_required || res.status === 401);
      throw err;
    }
    return data;
  }

  // --- Alerts on this phone --------------------------------------------------------------------
  const ALERT_PHONE_KEY = "vesper_alert_phone";
  function thisDevice() {
    const ua = navigator.userAgent;
    if (/iPhone/.test(ua)) return { name: "iPhone", noun: "phone", title: "Phone", apple: true };
    // iPads say they are Macs, but only iPads have a touch screen.
    if (/iPad/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1)) return { name: "iPad", noun: "iPad", title: "iPad", apple: true };
    if (/Android/.test(ua)) return { name: "Android phone", noun: "phone", title: "Phone" };
    return { name: /Macintosh/.test(ua) ? "Mac" : /Windows/.test(ua) ? "Windows computer" : "Linux computer", noun: "computer", title: "Computer" };
  }
  function alertPhoneId() { try { return localStorage.getItem(ALERT_PHONE_KEY); } catch (_) { return null; } }
  function setAlertPhoneId(id) { try { if (id) localStorage.setItem(ALERT_PHONE_KEY, id); else localStorage.removeItem(ALERT_PHONE_KEY); } catch (_) {} }

  async function turnOnAlerts(device) {
    state.alertsBusy = true;
    try {
      // First, because iPhones only ask in direct answer to the tap.
      const allowed = await Notification.requestPermission();
      if (allowed !== "granted") {
        showToast(allowed === "denied" ? "Alerts were not allowed" : "Alerts are still off");
        return;
      }
      renderSettings();
      await navigator.serviceWorker.register("/sw.js");
      const { pushManager } = await navigator.serviceWorker.ready;
      const { key } = await api("GET", "/api/settings/notifications/phones");
      const old = await pushManager.getSubscription();
      if (old) await old.unsubscribe();
      const sub = await pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
      try {
        const { id } = await api("POST", "/api/settings/notifications/phones", { ...sub.toJSON(), name: device.name });
        setAlertPhoneId(id);
      } catch (err) { await sub.unsubscribe(); throw err; }
      showToast(`Alerts are on for this ${device.noun}`);
    } catch (err) {
      showToast(`Alerts are off: ${err.message}`);
    } finally {
      state.alertsBusy = false;
      await refreshOverview();
      renderSettings();
    }
  }

  async function turnOffAlerts(phone, device) {
    if (phone.id === alertPhoneId()) {
      const reg = await navigator.serviceWorker?.getRegistration();
      const sub = await reg?.pushManager?.getSubscription();
      if (sub) await sub.unsubscribe().catch(() => {});
      setAlertPhoneId(null);
    }
    act("DELETE", `/api/settings/notifications/phones/${enc(phone.id)}`, undefined, device ? `Alerts are off for this ${device.noun}` : `${phone.name} gets no more alerts`);
  }

  /** Phones only allow alerts from a secure address, and the Hub ties them to a parent's Tailscale login. */
  function canGetAlertsHere() { return window.isSecureContext && state.overview.auth_mode === "tailscale"; }

  /** What a parent can do about alerts on the device they are holding. */
  function thisDeviceAlerts(phones, tailscaleUrl) {
    const device = thisDevice();
    const here = phones.find((p) => p.id === alertPhoneId());
    const say = (title, text, ...actions) => el("div", { id: "alerts-here" },
      el("div", { class: "row-title" }, title), el("div", { class: "kid-sub" }, text),
      actions.length ? el("div", { class: "btn-row mt-10" }, ...actions) : null);
    const secure = canGetAlertsHere();
    if (!secure && tailscaleUrl) {
      return say("Open Vesper over Tailscale to get alerts", "Phones only allow alerts from a secure address, and this page is not open over one. On your phone, connect Tailscale and open this address:",
        codeLine(tailscaleUrl, "Address copied"));
    }
    if (!secure) {
      return say("Phone alerts need Tailscale", "Phones only allow alerts from a secure address, and home Wi-Fi alone doesn't have one. Set up Tailscale, or use an alert service below.",
        btn("Set Up Tailscale", "sm", () => navigate("settings/access")));
    }
    if (!("PushManager" in window) || !("Notification" in window)) {
      return device.apple
        ? say("Add Vesper to your Home Screen", `An ${device.name} only sends alerts for apps on the Home Screen. In Safari, tap Share, then Add to Home Screen. Open Vesper from there and come back to this page.`)
        : say("This browser can't show alerts", "Open Vesper in Chrome, Firefox or Safari instead.");
    }
    if (Notification.permission === "denied") {
      return say("Alerts from Vesper are blocked", `Allow notifications for Vesper in this ${device.noun}'s settings, then open this page again.`);
    }
    if (here && Notification.permission === "granted") {
      return say(`Alerts are on for this ${device.noun}`, "Tapping an alert opens the request.",
        btn(`Turn Off on This ${device.title}`, "sm", () => turnOffAlerts(here, device)));
    }
    return say("Know when a child asks for time", `Your ${device.noun} asks once for permission.`,
      btn(state.alertsBusy ? "Turning On…" : `Get Alerts on This ${device.title}`, "hot", () => turnOnAlerts(device), { disabled: state.alertsBusy }));
  }

  async function act(method, path, body, toastMsg, { refresh = true, onSuccess } = {}) {
    try {
      const res = await api(method, path, body);
      if (onSuccess) onSuccess(res);
      if (toastMsg) showToast(typeof toastMsg === "function" ? toastMsg(res) : toastMsg);
      if (refresh) refreshOverview();
      return res;
    } catch (err) {
      showToast(err.message);
      return null;
    }
  }

  /** Runs several requests as one action: one message and one refresh, or the first error. */
  async function runSteps(steps, toastMsg) {
    try { await steps(); showToast(toastMsg); refreshOverview(); } catch (err) { showToast(err.message); }
  }

  async function setHomeWifi(enabled, port) {
    if (state.busyWifi) return;
    state.busyWifi = true;
    renderCurrentTab();
    await act("POST", "/api/setup/lan", { enabled, port }, (res) =>
      !enabled ? "Home Wi-Fi is off. Only this computer can open Vesper here"
        : res.data?.payload?.web_access?.lan_problem ? "Home Wi-Fi is on, but other devices can't reach this computer yet" : "Home Wi-Fi is on",
      { refresh: false });
    await refreshOverview();
    state.busyWifi = false;
    renderCurrentTab();
  }

  /** What keeps a computer on home Wi-Fi from finding this Hub, with the button that fixes it. */
  function homeWifiHelp(setup) {
    const wifi = setup.web_access || {};
    const say = (text, ...actions) => el("div", { class: "home-wifi mb-10" },
      el("div", { class: "kid-sub" }, text), el("div", { class: "btn-row mt-8" }, ...actions));
    const access = (label) => btn(label, "sm", () => navigate("settings/access"));
    if (!wifi.lan_enabled) {
      const why = setup.tailscale?.serve_active
        ? "Computers on your Tailscale appear by themselves. For one that only uses home Wi-Fi, turn on Home Wi-Fi."
        : "Turn on Home Wi-Fi so the computer can find this Hub.";
      return setup.pin_configured
        ? say(why, btn(state.busyWifi ? "Turning On…" : "Turn On Home Wi-Fi", setup.tailscale?.serve_active ? "sm" : "hot sm", () => setHomeWifi(true, wifi.local_port), { disabled: state.busyWifi }))
        : say(`${why} It needs a Parent PIN first.`, access("Set a Parent PIN"));
    }
    if (wifi.lan_problem === "firewall") {
      return say("This computer's firewall keeps phones and laptops on home Wi-Fi out.", btn(state.busyWifi ? "Letting It In…" : "Let Home Wi-Fi In", "hot sm", () => setHomeWifi(true, wifi.local_port), { disabled: state.busyWifi }));
    }
    if (wifi.lan_problem === "port_in_use") {
      return say(`Another program on this computer uses port ${wifi.local_port}, so Home Wi-Fi doesn't work. Choose another port.`, access("Change the Port"));
    }
    return null;
  }

  function setupProgress(setup) {
    const ownerDone = Boolean(setup && setup.owner && setup.owner.username);
    const tsDone = Boolean(setup && setup.tailscale && setup.tailscale.serve_active);
    const pinDone = Boolean(setup && setup.pin_configured);
    const kidDone = Boolean(setup && setup.child_count > 0);
    const completed = [ownerDone, tsDone, pinDone, kidDone].filter(Boolean).length;
    return { ownerDone, tsDone, pinDone, kidDone, completed, total: 4, allDone: completed === 4 };
  }

  async function withBusyTailscale(fn) {
    if (state.busyTailscale) return;
    state.busyTailscale = true;
    renderCurrentTab();
    try { await fn(); } finally { state.busyTailscale = false; renderCurrentTab(); }
  }

  const claimOwner = (displayName, enableTailscale, currentPin) => withBusyTailscale(() =>
    act("POST", "/api/setup/claim-owner", { current_pin: currentPin?.value, display_name: (displayName || "").trim() || null, enable_tailscale: Boolean(enableTailscale), https_port: 8443 }, "Primary guardian claimed")
  );

  const configureTailscale = (port, disable) => withBusyTailscale(() => {
    const p = Number(port) || 8443;
    return act("POST", "/api/setup/tailscale", { https_port: p, disable: Boolean(disable) }, disable ? "Tailscale Serve disabled" : `Tailscale Serve active on :${p}`);
  });

  /** Enrolls a child. Given the computer the account was found on, also lets that computer manage them. */
  async function enrollChildWithPreset(username, displayName, presetId, device) {
    const cleanUser = username.trim();
    if (!cleanUser) { showToast("Enter a Linux username"); return false; }
    try {
      await api("POST", "/api/kids", { username: cleanUser, display_name: (displayName || "").trim() || null });
      if (device?.own_key) await api("POST", `/api/sync/devices/${enc(device.device_id)}/children`, { username: cleanUser });
      const preset = SCHEDULE_PRESETS.find((p) => p.id === presetId);
      if (preset) {
        const toWin = (s, e) => (preset.enforceHours === false || (s === "00:00" && e === "23:59")) ? [] : [{ start: `${s}:00`, end: `${e}:00` }];
        await api("PUT", `/api/kids/${enc(cleanUser)}/schedule`, {
          schedules: [
            { day_mask: 0b0011111, daily_limit_mins: preset.wd, allowed_windows: toWin(preset.wdStart, preset.wdEnd) },
            { day_mask: 0b1100000, daily_limit_mins: preset.we, allowed_windows: toWin(preset.weStart, preset.weEnd) },
          ],
        });
      }
      state.selectedKid = cleanUser;
      showToast(`Enrolled ${displayName || cleanUser}${preset ? ` with ${preset.label}` : ""}`);
      await refreshOverview();
      return true;
    } catch (err) {
      showToast(err.message);
      return false;
    }
  }

  function applyTheme(theme) {
    if (!theme || typeof theme !== "object") return;
    const root = document.documentElement;
    root.setAttribute("data-theme-mode", theme.mode === "light" ? "light" : "dark");
    const vars = [
      ["bg", theme.bg, 1], ["panel", theme.panel, 0], ["panel2", theme.panel2, 0], ["surface", theme.surface, 1],
      ["fg", theme.fg, 1], ["mute", theme.mute, 0], ["dim", theme.dim, 0], ["o1", theme.o1, 1],
      ["o2", theme.o2, 1], ["o3", theme.o3, 1], ["on-accent", theme.on_accent, 0],
      ["ok", theme.ok, 1], ["warn", theme.warn, 1], ["danger", theme.danger, 1], ["plan", theme.plan, 1],
    ];
    for (const [name, val, withRgb] of vars) {
      if (typeof val !== "string" || !/^#[0-9a-fA-F]{6}$/.test(val)) continue;
      root.style.setProperty(`--${name}`, val);
      if (withRgb) {
        root.style.setProperty(`--${name}-rgb`, `${parseInt(val.slice(1, 3), 16)}, ${parseInt(val.slice(3, 5), 16)}, ${parseInt(val.slice(5, 7), 16)}`);
      }
    }
    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta && theme.bg) meta.setAttribute("content", theme.bg);
    const tag = document.getElementById("themeTag");
    if (tag && theme.name) tag.textContent = theme.name.replace(/-/g, " ");
  }

  function setAuthGate(show, msg) {
    const gate = document.getElementById("authGate");
    const errEl = document.getElementById("authError");
    if (gate) gate.classList.toggle("hidden", !show);
    if (errEl) errEl.textContent = show ? (msg || "") : "";
    if (show) { const inp = document.getElementById("authPinInput"); if (inp) setTimeout(() => inp.focus(), 50); }
  }

  async function refreshOverview(fromBackground) {
    const request = ++state.overviewRequests;
    try {
      const reply = await api("GET", "/api/overview");
      if (request <= state.signedOutAfter) return;
      setAuthGate(false);
      // An older reply that arrives late is dropped; the newer one is drawn again instead.
      if (request > state.overviewShown) { state.overviewShown = request; state.overview = reply; }
      const data = state.overview;
      if (data.theme) applyTheme(data.theme);
      if (data.version) {
        if (!state.loadedVersion) {
          state.loadedVersion = data.version;
        } else if (data.version !== state.loadedVersion && !state.reloadingForVersion) {
          state.reloadingForVersion = true;
          showToast(`Updated to Vesper v${data.version} — reloading console…`);
          Promise.resolve()
            .then(() => ("caches" in window) ? caches.keys().then((ks) => Promise.all(ks.map((k) => caches.delete(k)))) : null)
            .catch(() => {})
            .finally(() => setTimeout(() => window.location.reload(), 1200));
        }
        const ver = `v${data.version}`;
        const vSide = document.getElementById("appVersion"), vTop = document.getElementById("topVersion");
        if (vSide) vSide.textContent = ver;
        if (vTop) vTop.textContent = ver;
      }
      const owner = data.setup && data.setup.owner;
      document.getElementById("actorLabel").textContent = owner ? `${owner.display_name} · Owner` : (data.actor || "Guardian");
      const kids = data.children || [];
      if (kids.length > 0 && !kids.some((k) => k.status.child.username === state.selectedKid)) {
        state.selectedKid = kids[0].status.child.username;
      }
      if (state.activityKid && !kids.some((k) => k.status.child.username === state.activityKid)) {
        state.activityKid = "";
      }
      const badge = document.getElementById("reqBadge");
      const count = (data.pending_requests || []).length;
      badge.textContent = String(count);
      badge.classList.toggle("hidden", count === 0);
      if ((data.pending_requests || []).some((r) => r.kind === "unlock_app") && state.installedApps === null) {
        loadInstalledApps(false);
      }
      document.getElementById("setupDot").classList.toggle("hidden", setupProgress(data.setup).allDone);
      if (!fromBackground || !isEditingForm()) renderCurrentTab();
      if (state.tab === "activity" && !fromBackground) loadActivityReports();
      if (!state.sseConnected) connectSse();
      if (state.pendingRoute) {
        const route = state.pendingRoute;
        state.pendingRoute = "";
        applyRoute(route, { fromHash: true });
      }
    } catch (err) {
      if (err && err.authRequired) { setAuthGate(true, ""); return; }
      if (!state.overview) { renderStartFailed(err); return; }
      if (!fromBackground) showToast(err.message);
    }
  }

  // The first load failed, so there is nothing to draw yet. A link opened meanwhile waits in pendingRoute.
  function renderStartFailed(err) {
    setLiveLabel(false, "Offline");
    mountKeepScroll(document.getElementById("tab-overview"), [el("div", { class: "card hotp" },
      el("div", { class: "kid-name" }, err.status ? "The Vesper Hub answered with an error" : "Can't reach the Vesper Hub"),
      el("div", { class: "kid-sub" }, err.status ? err.message : "Check that the Hub computer is on, and that this device is on your home Wi-Fi or Tailscale."),
      el("div", { class: "btn-row mt-10" }, btn("Try Again", "hot", (e) => { e.target.disabled = true; e.target.textContent = "Trying…"; refreshOverview(); }))
    )]);
  }

  async function loadReport(username) {
    if (!username) return;
    const data = await act("GET", `/api/kids/${enc(username)}/report?days=7`, undefined, null, { refresh: false });
    if (data) { state.reportCache[username] = data; if (state.tab === "activity") renderActivity(); }
  }

  async function loadAllReports() {
    const data = await act("GET", "/api/activity/report?days=7", undefined, null, { refresh: false });
    if (data) { Object.assign(state.reportCache, data.children); if (state.tab === "activity") renderActivity(); }
  }

  function loadActivityReports() {
    const kids = state.overview?.children || [];
    if (kids.length === 0) return;
    if (kids.length > 1 && !state.activityKid) {
      loadAllReports();
    } else {
      loadReport(state.activityKid || kids[0].status.child.username);
    }
  }

  async function loadInstalledApps(force) {
    if (state.loadingApps || (state.installedApps !== null && !force)) return;
    state.loadingApps = true;
    if (state.tab === "rules") renderRules();
    try {
      const data = await api("GET", "/api/apps/installed");
      state.installedApps = Array.isArray(data.apps) ? data.apps : [];
    } catch (err) {
      state.installedApps = [];
      showToast(err.message);
    } finally {
      state.loadingApps = false;
      if (state.tab === "rules") renderRules();
    }
  }

  function parseHashRoute(rawHash) {
    const clean = String(rawHash || "").replace(/^#\/?/, "").trim();
    if (!clean || clean.startsWith("ticket=")) return null;
    const parts = clean.split("/").map((p) => {
      try { return decodeURIComponent(p); } catch (_) { return p; }
    }).filter(Boolean);
    if (parts.length === 0) return null;
    const rawTab = parts[0].toLowerCase();
    const tab = rawTab === "setup" ? "settings" : rawTab;
    if (!["overview", "requests", "rules", "activity", "settings"].includes(tab)) return null;
    return { tab, seg1: parts[1] || "", seg2: parts[2] || "" };
  }

  function scrollAndFlash(elId) {
    if (!elId) return;
    requestAnimationFrame(() => {
      const target = document.getElementById(elId);
      if (!target) return;
      target.scrollIntoView({ behavior: "smooth", block: "start" });
      target.classList.add("flash-target");
      setTimeout(() => target.classList.remove("flash-target"), 1100);
    });
  }

  function applyRoute(routeStr, opts = {}) {
    const parsed = parseHashRoute(routeStr);
    if (!parsed) return false;
    const kids = state.overview?.children || [];
    const hasKid = (u) => u && kids.some((k) => k.status.child.username.toLowerCase() === u.toLowerCase());
    const canonicalKid = (u) => kids.find((k) => k.status.child.username.toLowerCase() === u.toLowerCase())?.status.child.username || "";
    let focusId = "";

    if (parsed.tab === "rules") {
      if (parsed.seg1 && hasKid(parsed.seg1)) { state.selectedKid = canonicalKid(parsed.seg1); state.rulesAllKids = false; }
      const sec = (parsed.seg2 || (!hasKid(parsed.seg1) ? parsed.seg1 : "")).toLowerCase();
      if (["schedule", "focus", "apps", "web"].includes(sec)) focusId = `sec-rules-${sec}`;
    } else if (parsed.tab === "activity") {
      state.activityKid = "";
      state.expandedWebDomain = "";
      [parsed.seg1, parsed.seg2].forEach((seg, i) => {
        const s = seg.toLowerCase();
        if (i === 0 && s !== "all" && hasKid(seg)) {
          state.activityKid = canonicalKid(seg);
        } else if (s === "websites" || s === "urls") {
          state.webActivityView = s === "urls" ? "urls" : "domains";
          focusId = "sec-activity-web";
        } else if (s === "apps") {
          focusId = "sec-activity-apps";
        } else if ((i === 1 || s !== "all") && AUDIT_CATEGORIES.some((c) => c.id === s)) {
          state.auditCategory = s;
          state.auditVisibleCount = 20;
          focusId = "sec-activity-audit";
        }
      });
    } else if (parsed.tab === "settings" && parsed.seg1) {
      const sec = parsed.seg1.toLowerCase();
      if (["access", "maint", "gliff", "alerts", "advanced", "local_ai"].includes(sec)) {
        state.openSections[sec] = true;
        focusId = `sec-settings-${sec}`;
      } else if (["computers", "accounts"].includes(sec)) {
        focusId = `sec-settings-${sec}`;
      }
    }

    setTab(parsed.tab, { updateHash: !opts.fromHash, explicitHash: routeStr.replace(/^#\/?/, "") });
    if (focusId) scrollAndFlash(focusId);
    return true;
  }

  function navigate(routeStr) {
    if (!state.overview) {
      state.pendingRoute = routeStr;
      return;
    }
    applyRoute(routeStr, { fromHash: false });
  }

  function setTab(tab, opts = {}) {
    state.tab = tab;
    state.hoursDraft = null;
    const titles = {
      overview: ["Family Overview", "Guardian Console"],
      requests: ["Pending Requests", "1-Tap Time Approvals"],
      rules: ["Schedules, Apps & Web", "Per-Child Policy Engine"],
      activity: ["Activity & Reports", "7-Day Usage & Audit Trail"],
      settings: ["Setup & Settings", "Devices, Accounts & Access"],
    };
    const [h, sub] = titles[tab] || ["Vesper", "Guardian Console"];
    document.getElementById("pageTitle").textContent = h;
    document.getElementById("topSub").textContent = sub;
    document.querySelectorAll(".nav-btn").forEach((b) => b.classList.toggle("active", b.dataset.tab === tab));
    document.querySelectorAll(".tab-panel").forEach((p) => p.classList.toggle("active", p.id === `tab-${tab}`));
    if (opts.updateHash !== false) {
      const nextHash = `#${opts.explicitHash || tab}`;
      if (window.location.hash !== nextHash) {
        try { history.pushState(null, "", nextHash); } catch (_) { window.location.hash = nextHash; }
      }
    }
    if (tab === "activity") loadActivityReports();
    if (tab === "rules" && state.installedApps === null) loadInstalledApps(false);
    renderCurrentTab();
  }

  function renderCurrentTab() {
    if (!state.overview) return;
    ({ overview: renderOverview, requests: renderRequests, rules: renderRules, activity: renderActivity, settings: renderSettings })[state.tab]?.();
  }

  const presetChips = (rerender) => el("div", { class: "btn-row mt-10 mb-10" },
    ...SCHEDULE_PRESETS.map((p) => btn(p.label, `chip${state.enrollPreset === p.id ? " selected" : ""}`, () => { state.enrollPreset = p.id; rerender(); }))
  );

  const candidateButtons = (candidates) => candidates.length > 0
    ? el("div", { class: "btn-row mb-10" }, ...candidates.map((c) => btn(`+ 1-Click Enroll ${c.display_name} (@${c.username}${c.admin ? ", administrator" : ""})`, "hot sm", () => enrollChildWithPreset(c.username, c.display_name, state.enrollPreset))))
    : null;

  // The Hub this home already has, while this computer is set up as nothing yet. Empty once a parent asks for a second one.
  const foundHub = (setup) => setup.owner || state.secondHub ? "" : (setup.pair_code?.discovered_hubs?.[0] || "").replace(/ \([^()]*\)$/, "");

  function renderFoundHubCard(hub) {
    const choice = (title, sub, ...body) => el("div", { class: "setup-step" },
      el("div", { class: "step-head" }, el("div", { class: "step-title" }, title)), el("div", { class: "kid-sub" }, sub), ...body);
    return el("div", { class: "card hotp", style: "margin-bottom:16px;" },
      cardHead("New Computer", null, `Your family already has a Vesper Hub: ${hub}`, "One is enough. What is this computer?"),
      el("div", { class: "setup-steps" },
        choice("A parent's computer", "Run this in a terminal here. A parent then allows this computer on the Hub.",
          codeLine("vesperctl setup parent", "Command copied", "Copy", "mt-10")),
        choice("A child's computer", "Open Vesper on your phone or on a parent's computer. This computer is listed there. Click Claim, then type the 6-digit code that this computer shows."),
        choice("Something else", "To move your Hub to this computer, run this in a terminal here. A family doesn't need a second Hub.",
          codeLine("sudo vesperctl setup hub", "Command copied", "Copy", "mt-10"),
          el("div", { class: "btn-row mt-10" }, btn("Set Up a Second Hub", "sm", () => { state.secondHub = true; renderCurrentTab(); })))
      )
    );
  }

  // Shown only while the owner, the PIN or remote access is missing, and lists only the missing steps.
  function renderSetupWizardCard() {
    const setup = state.overview.setup || {};
    const ts = setup.tailscale || {};
    const prog = setupProgress(setup);
    const ownerNameInput = el("input", { type: "text", placeholder: "Your name (e.g. Mom / Dad / Guardian)", value: "" });
    const pinInput = pinInputEl("Choose a Parent PIN (6 or more digits)");
    // A PIN set before anyone claimed the Hub proves who may claim it.
    const claimPin = setup.pin_configured ? pinInputEl("Parent PIN") : null;

    const stepBox = (num, title, pill, sub, ...body) => el("div", { class: "setup-step" },
      el("div", { class: "step-head" }, el("div", { class: "step-title" }, el("span", { class: "step-num" }, num), title), pill),
      el("div", { class: "kid-sub" }, sub), ...body
    );

    return el("div", { class: "card hotp", style: "margin-bottom:16px;" },
      cardHead("Guardian Onboarding", `${prog.completed} of ${prog.total} ready`,
        "Finish setting up Vesper",
        "Claim ownership on your machine and finish these steps right from your Guardian Console.",
        makePill("warn", `${prog.completed}/${prog.total}`)),
      el("div", { class: "progress-track" }, el("div", { class: "progress-fill", style: `width:${Math.round((prog.completed / prog.total) * 100)}%` })),
      el("div", { class: "setup-steps" },
        !prog.ownerDone ? stepBox("1", "Primary Guardian (Owner)",
          makePill("warn", "Unclaimed"),
          "Set yourself as the household owner. Locks this console to your Tailscale identity and prevents accidental self-lockout.",
          el("form", { class: "inline-form", onSubmit: (e) => { e.preventDefault(); claimOwner(ownerNameInput.value, !ts.serve_active && ts.installed, claimPin); } },
            ownerNameInput, claimPin, submitBtn(state.busyTailscale ? "Claiming..." : "Claim Ownership", "hot", { disabled: state.busyTailscale })
          )
        ) : null,

        !prog.tsDone ? stepBox("2", "Tailscale Private HTTPS & Phone PWA",
          makePill(ts.running ? "warn" : "danger", ts.running ? "Not Exposed" : "Tailscale Offline"),
          ts.running ? `Tailscale is connected (${ts.dns_name || "host"}). Click once to enable private HTTPS on :8443.`
            : "Install and sign into Tailscale on this machine, then click Enable.",
          el("div", { class: "btn-row mt-10" }, btn(state.busyTailscale ? "Enabling Tailscale Serve..." : "1-Click Enable Tailscale Serve (:8443)", "hot", () => configureTailscale(8443, false), { disabled: state.busyTailscale || !ts.installed }))
        ) : null,

        !prog.pinDone ? stepBox("3", "Parent Unlock PIN",
          makePill("warn", "Not Set"),
          "Lets you type a quick PIN right on your child's screen for instant extra time (Argon2id hashed, 3-strikes protected).",
          el("form", {
            class: "inline-form",
            onSubmit: (e) => { e.preventDefault(); const pin = pinInput.value; pinInput.value = ""; act("POST", "/api/settings/pin", { pin }, "Parent PIN configured"); },
          }, pinInput, submitBtn("Save PIN", "hot"))
        ) : null
      )
    );
  }

  function childDisplayName(username) {
    const kids = state.overview?.children || [];
    const found = kids.find((k) => k.status?.child?.username === username);
    return found?.status?.child?.display_name || username;
  }

  const APP_KEY_PREFIXES = [
    ["category", "category:"], ["steam_app_id", "steam:"], ["flatpak", "flatpak:"], ["desktop_id", "desktop:"],
    ["android_package", "android:"], ["apple_bundle_id", "ios:"], ["binary", "bin:"],
  ];
  const FUN_TIME_KEY = "category:fun-time";
  const CATEGORY_LABELS = new Map([["games", "All Games"], ["chat", "Chat & Social Apps"], ["browsers", "Web Browsers"], ["terminals", "Terminals"]]);

  function appRuleTargetKey(rule) {
    const mt = String(rule?.match_type || "").toLowerCase();
    const mv = String(rule?.match_value || "").trim();
    const prefix = APP_KEY_PREFIXES.find(([type]) => type === mt)?.[1];
    // A website is given time by its address.
    if (!mv || !prefix || (mt === "category" && mv.includes("."))) return rule?.domain || mv;
    const id = mt === "category" || mt === "binary" ? mv.toLowerCase() : mv;
    if ((mt === "category" ? id : mv).startsWith(prefix)) return id;
    return prefix + (mt === "desktop_id" ? id.replace(/\.desktop$/i, "") : id);
  }

  function titleCaseToken(str) {
    return String(str || "")
      .split(/[-_\s]+/)
      .filter(Boolean)
      .map((p) => p.charAt(0).toUpperCase() + p.slice(1))
      .join(" ");
  }

  function formatTargetLabel(username, target) {
    const raw = String(target || "").trim();
    if (!raw) return "";
    const low = raw.toLowerCase();
    if (low === FUN_TIME_KEY) return "Fun time";
    const kidItem = (state.overview?.children || []).find((c) => c.status?.child?.username === username);
    if (kidItem) {
      const matchedRule = (kidItem.app_rules || []).find((r) => {
        const key = appRuleTargetKey(r).toLowerCase();
        return key === low || String(r.id || "").toLowerCase() === low || String(r.match_value || "").toLowerCase() === low;
      });
      if (matchedRule && matchedRule.label) return matchedRule.label;
      const matchedGame = (kidItem.status?.requestable_games || []).find((g) => String(g.app_key || "").toLowerCase() === low);
      if (matchedGame && matchedGame.label) return matchedGame.label;
      const matchedUsage = (kidItem.status?.app_usage_today || []).find((u) => String(u.app_key || "").toLowerCase() === low);
      if (matchedUsage && matchedUsage.app_label) return matchedUsage.app_label;
    }
    const matchedInstalled = (state.installedApps || []).find((a) => appRuleTargetKey(a).toLowerCase() === low);
    if (matchedInstalled && matchedInstalled.label) return matchedInstalled.label;
    const prefix = APP_KEY_PREFIXES.find(([, p]) => low.startsWith(p))?.[1];
    if (!prefix) return raw;
    const id = raw.slice(prefix.length).trim();
    if (prefix === "category:") return CATEGORY_LABELS.get(id.toLowerCase()) || (id ? titleCaseToken(id.toLowerCase()) : "Apps");
    if (prefix === "steam:") return `Steam Game #${id}`;
    if (prefix === "bin:") return titleCaseToken(id);
    // Reverse-DNS IDs are named by their last part.
    const dotted = prefix === "desktop:" ? id.replace(/\.desktop$/i, "") : id;
    return titleCaseToken(dotted.split(".").pop() || dotted);
  }

  function formatRequestKind(kind) {
    return ({ more_time: "Extra screen time", downtime_bypass: "Bedtime / downtime bypass", unlock_app: "App unlock" })[kind]
      || String(kind || "request").replace(/_/g, " ");
  }

  function requestCooldownInfo(username, elig) {
    if (!elig || elig.allowed !== false) return null;
    const isCooldown = elig.reason === "approved_cooldown";
    const isPending = elig.reason === "pending_request";
    const waitText = elig.wait_secs > 0 ? fmtSecs(elig.wait_secs) : "";
    const retryTime = fmtAuditTime(elig.retry_at);
    const expiresTime = fmtAuditTime(elig.grant_expires_at);
    const targetLabel = formatTargetLabel(username, elig.active_target);
    const grantLabel = elig.active_kind === "unlock_app" && targetLabel
      ? `App unlock · ${targetLabel}`
      : (elig.active_kind ? formatRequestKind(elig.active_kind) : (isPending ? "Pending request" : "Approved request"));
    const pillText = isCooldown
      ? (waitText ? `Cooldown ${waitText}` : "Cooldown")
      : (isPending ? "Req Pending" : "Requests Paused");
    let detail = elig.message || (isCooldown ? "Waiting until 10m before approved time expires" : "Requests temporarily paused");
    if (isPending) detail = "Request already pending — new requests paused until resolved";
    else if (isCooldown && retryTime) detail = `Can request again at ${retryTime}${expiresTime ? ` (10m before ${expiresTime} expiry)` : ""}`;
    else if (isCooldown && waitText) detail = `Can request again after ${waitText} of active use (10m before grant ends)`;
    return {
      isCooldown,
      grantLabel,
      pillText,
      detail,
      summaryLine: `${grantLabel} · ${detail}`,
    };
  }

  function renderRequestCard(r) {
    const kidName = childDisplayName(r.username);
    const targetLabel = r.target ? formatTargetLabel(r.username, r.target) : "";
    const resolve = (approve, mins) => {
      const granted = mins || r.requested_mins;
      const okMsg = r.kind === "unlock_app" && targetLabel
        ? `Unlocked ${targetLabel} (+${granted}m) for ${kidName}`
        : `Approved +${granted}m for ${kidName}`;
      return act("POST", `/api/requests/${enc(r.id)}/resolve`, { approve, override_mins: mins || null },
        approve ? okMsg : `Denied request for ${kidName}`);
    };
    const kindLabel = formatRequestKind(r.kind);
    const headline = r.kind === "unlock_app"
      ? (targetLabel ? `${kidName} asked to unlock ${targetLabel} (+${r.requested_mins}m)` : `${kidName} asked to unlock an app (+${r.requested_mins}m)`)
      : (r.kind === "downtime_bypass"
        ? `${kidName} asked for +${r.requested_mins}m past bedtime`
        : `${kidName} asked for +${r.requested_mins}m`);
    const subtitle = r.target
      ? `@${r.username} · ${kindLabel}${targetLabel && targetLabel !== r.target ? ` · ${r.target}` : ""}`
      : `@${r.username} · ${kindLabel}`;
    return el("div", { class: "card hotp" },
      el("div", { class: "card-head" },
        el("div", null, el("div", { class: "kid-name" }, headline), el("div", { class: "kid-sub mono" }, subtitle)),
        makePill("warn", "Pending")
      ),
      r.note ? el("p", { style: "margin:0 0 14px;color:var(--fg);font-size:14px;" }, `“${r.note}”`) : null,
      el("div", { class: "btn-row" },
        btn(`Approve +${r.requested_mins}m`, "hot", () => resolve(true, r.requested_mins)),
        r.requested_mins !== 15 ? btn("+15m", "ok", () => resolve(true, 15)) : null,
        r.requested_mins !== 30 ? btn("+30m", "ok", () => resolve(true, 30)) : null,
        r.kind === "unlock_app" && r.requested_mins !== 60 ? btn("+1h", "ok", () => resolve(true, 60)) : null,
        btn("Deny", "danger", () => resolve(false))
      )
    );
  }

  const inputGroupFix = (username, computer) => ["run ", el("code", { class: "mono" }, `sudo gpasswd -d ${username} input`), ` on ${computer} from a parent's account, then restart that computer. Did you already run it? Then only the restart is missing: programs that were running keep the group until then.`];

  function renderUnclaimedRow(u, rerender) {
    const expanded = state.connectingDeviceId === u.device_id;
    const cands = u.candidate_users || [];
    const admins = cands.filter((c) => c.admin);
    const challenge = (deviceName, extra) => api("POST", "/api/pair/challenge", { device_id: u.device_id, device_name: deviceName, kids: state.connectingKids, kids_chosen: cands.length > 0, prefer_lan: u.transport === "lan", ...extra });
    let form = null;
    if (expanded) {
      // Only Omarchy's tray and the tablet app show the code by themselves.
      const inTerminal = !u.is_omarchy && !isMobileHost(u);
      const codeIn = el("input", { type: "text", class: "mono", placeholder: "482-917", inputmode: "numeric", maxlength: "9" });
      const nameIn = el("input", { type: "text", value: u.hostname || "kids-pc", placeholder: "e.g. alex-laptop" });
      const kidBoxes = cands.map(({ username, display_name, admin }) => {
        const box = makeCheckbox(state.connectingKids.includes(username), `${display_name || username} (@${username})${admin ? " · administrator" : ""}`);
        // Accept on that computer connects the children ticked here.
        box.input.addEventListener("change", async () => {
          state.connectingKids = cands.map((c) => c.username).filter((name) => name === username ? box.input.checked : state.connectingKids.includes(name));
          try { await challenge(nameIn.value.trim() || u.hostname, { keep_code: true }); } catch (e) { showToast(e.message); }
        });
        return box;
      });
      form = el("form", {
        class: "sub-box",
        onSubmit: (e) => {
          e.preventDefault();
          const code = codeIn.value.trim();
          if (!code) { showToast("Enter the 6-digit code from the kid's computer"); return; }
          if (cands.length > 0 && state.connectingKids.length === 0) { showToast("Tick your child's account first"); return; }
          const dName = nameIn.value.trim() || u.hostname;
          act("POST", "/api/pair/approve", {
            device_id: u.device_id, code, device_name: dName,
            kids: state.connectingKids, prefer_lan: u.transport === "lan",
          }, `Connected ${dName}!`, { onSuccess: () => { state.connectingDeviceId = ""; setTimeout(() => refreshOverview(true), 2500); } });
        },
      },
        el("div", { class: "kid-sub mb-8" }, ...[u.code_ready
          ? inTerminal
            ? ["Type the 6-digit code from the terminal where you installed Vesper on ", u.hostname, ". If no code is there, run ", el("code", { class: "mono" }, "sudo vesperctl setup pair-code"), ` on that computer (${u.attempts_remaining || 5} tries left):`]
            : `A 6-digit code is now showing on ${u.hostname}'s screen — enter it below OR click "Accept & Connect" directly on ${u.hostname} (${u.attempts_remaining || 5} tries left):`
          : `Requesting a fresh 6-digit code from ${u.hostname} (takes a few seconds)…`].flat()),
        el("div", { class: "form-grid two" }, field("6-digit Pair Code", codeIn), field("Friendly machine name", nameIn)),
        kidBoxes.length > 0 ? el("div", { class: "mt-10" },
          el("div", { class: "kid-sub", style: "margin-bottom:6px;font-weight:500;" }, "Will auto-create child account(s) on this Hub and start managing immediately:"),
          ...kidBoxes.map((box) => el("div", { style: "margin-bottom:4px;" }, box.row))
        ) : null,
        admins.length > 0 ? el("div", { class: "kid-sub mt-8 claim-admins" },
          "An administrator can change Vesper's rules and turn it off, so Vesper never ticks one for you. If your child uses ",
          admins.length === 1 ? el("code", { class: "mono" }, admins[0].username) : "one of these accounts",
          `, first make sure that a parent has an administrator account on ${u.hostname}. Then take your child's account there out of the groups wheel, sudo and vesper-admin.`
        ) : null,
        ...cands.filter((c) => c.input_group).map((c) => el("div", { class: "kid-sub mt-8 claim-input" },
          "The account ", el("code", { class: "mono" }, c.username), ` is in the group input on ${u.hostname}, so it can read every key typed there. If your child uses it, `, ...inputGroupFix(c.username, u.hostname)
        )),
        kidBoxes.length === 0 && !isMobileHost(u) ? el("div", { class: "kid-sub mt-8" },
          `Vesper found no account for a child on ${u.hostname}. It leaves out parents and administrators of this Hub. Create an account for your child there first.`
        ) : null,
        el("div", { class: "btn-row mt-10" },
          submitBtn("Confirm & Pair", "hot sm"),
          btn("Re-send Code", "sm", async () => {
            try { await challenge(nameIn.value.trim() || u.hostname); showToast(`Sent fresh code request to ${u.hostname}`); } catch (e) { showToast(e.message); }
          }),
          btn("Cancel", "sm ml-auto", () => { state.connectingDeviceId = ""; rerender(); })
        )
      );
    }

    return el("div", { style: "padding:10px 0;border-bottom:1px solid var(--line);" },
      el("div", { class: "card-head", style: "margin:0;" },
        el("div", null,
          el("div", { class: "row-title" }, u.hostname),
          el("div", { class: "kid-sub mono" }, `${u.is_omarchy ? "Omarchy" : (u.distro || "Linux")} · v${u.version}${u.address ? ` · ${u.address}` : ""}${cands.length ? ` · accounts: ${cands.map((c) => c.username).join(", ")}` : ""}`)
        ),
        el("div", { class: "btn-row gap-6" },
          makePill("plan", u.transport === "tailscale" ? "Tailscale" : u.transport === "lan" ? "Home Wi-Fi" : "Direct"),
          btn(expanded ? "Close" : "Claim", expanded ? "sm" : "hot sm", async () => {
            if (expanded) { state.connectingDeviceId = ""; rerender(); return; }
            state.connectingDeviceId = u.device_id;
            state.connectingKids = cands.filter((c) => !c.admin).map((c) => c.username);
            rerender();
            try {
              await challenge(u.hostname);
              showToast(`Requested a code from ${u.hostname}`);
            } catch (e) { showToast(e.message); }
          })
        )
      ),
      form
    );
  }

  async function scanForKidComputers() {
    await refreshOverview(false);
    const unclaimed = state.overview?.sync?.unclaimed || [];
    const setup = state.overview?.setup || {};
    const lanOn = Boolean(setup.web_access?.lan_enabled);
    const tsOn = Boolean(setup.tailscale?.serve_active);
    if (unclaimed.length > 0) {
      showToast(`Found ${unclaimed.length} unclaimed computer${unclaimed.length === 1 ? "" : "s"} — click Claim!`);
    } else if (!lanOn && tsOn) {
      showToast("None found yet — Tailscale discovery is ON; turn on Home Wi-Fi below if the kid's PC isn't on Tailscale");
    } else if (!lanOn && !tsOn) {
      showToast("Turn on Home Wi-Fi or Tailscale first so kid PCs can find this Hub");
    } else {
      showToast("Scanned — waiting for an unclaimed kid's PC to announce");
    }
  }

  /** What a parent's Lock or Unlock has done so far: the pill, or null, and a line for each computer still to come. */
  function lockProgress(st) {
    const all = st.lock_devices || [], name = st.child.display_name;
    const locking = st.access.lock_reason === "manual_lock";
    const waiting = all.filter((d) => !d.done), reachable = waiting.filter((d) => d.online);
    const notes = waiting.map(({ device_name: pc, online, reports }) => {
      if (!online) return locking ? `${pc} is offline. It locks when it connects.` : `${pc} is offline and still locked. It unlocks when it connects.`;
      if (!reports) return `${pc} locks within a minute. Its version of Vesper can't tell you when.`;
      return locking ? `${pc} is locking. ${name} gets 15 seconds' warning first.` : `${pc} is unlocking.`;
    });
    if (!locking) return { pill: reachable.length ? ["warn", "Unlocking…"] : null, notes };
    if (reachable.some((d) => d.reports)) return { pill: ["warn", "Locking…"], notes };
    if (waiting.length === 0 || all.some((d) => d.done) && reachable.length === 0) return { pill: ["danger", "Locked"], notes };
    return { pill: ["warn", reachable.length ? "Lock Sent" : "Lock Waiting"], notes };
  }

  const grantApp = (child, label, target, minutes) => act("POST", `/api/kids/${enc(child.username)}/grant`, {
    kind: "app_unlock", target, minutes, reason: `Unlocked ${label}`,
  }, `Unlocked ${label} (+${minutes}m) for ${child.display_name}`);

  function renderOverview() {
    const root = document.getElementById("tab-overview");
    const out = [];
    const kids = state.overview.children || [];
    const reqs = state.overview.pending_requests || [];
    const setup = state.overview.setup || { tailscale: {}, web_access: {} };
    const unclaimed = state.overview.sync?.unclaimed || [];
    const prog = setupProgress(setup);
    const activeCount = kids.filter((k) => k.status.online && !k.status.session_locked && k.status.access.allowed).length;

    const syncDevices = state.overview.sync?.devices || [];
    const onlinePcs = syncDevices.filter((d) => d.online).length;
    const kpi = (label, val, valCls, valStyle, cardCls, onClick) => el("div", { class: `kpi${cardCls ? ` ${cardCls}` : ""}`, onClick },
      el("div", { class: "caps", style: "color:var(--dim);" }, label),
      el("div", { class: `kpi-val${valCls ? ` ${valCls}` : ""}`, style: valStyle }, String(val))
    );
    const tailscaleReady = Boolean(setup.tailscale?.serve_active);
    out.push(el("div", { class: "kpi-strip" },
      kpi("Children", kids.length, "grad", "", "clickable", () => navigate("settings/accounts")),
      kpi("Active Now", activeCount, "", activeCount > 0 ? "color:var(--ok);" : ""),
      kpi("Requests", reqs.length, "", reqs.length > 0 ? "color:var(--o1);" : "", reqs.length > 0 ? "hotp clickable" : "clickable", () => navigate("requests")),
      tailscaleReady && syncDevices.length > 0
        ? kpi("Computers", `${onlinePcs}/${syncDevices.length}`, "mono",
            `font-size:18px;padding-top:3px;color:${onlinePcs > 0 ? "var(--ok)" : "var(--mute)"};`, "clickable", () => navigate("settings/computers"))
        : kpi("Tailscale", tailscaleReady ? `:${setup.tailscale.serve_port || 8443}` : "Setup", "mono",
            `font-size:16px;padding-top:4px;color:${tailscaleReady ? "var(--ok)" : "var(--o1)"};`, "clickable", () => navigate("settings/access"))
    ));

    const other = state.overview.replaced_by;
    if (other) {
      const pin = el("input", { type: "password", inputmode: "numeric", autocomplete: "off", "aria-label": "Parent PIN", placeholder: "Parent PIN" });
      const where = other.url ? ` at ${other.url.replace(/^https?:\/\//, "")}` : "";
      out.push(el("div", { class: "card hotp replaced" },
        makeEyebrow("Two Copies of This Hub", "Waiting for you"),
        el("div", { class: "row-title" }, "Is this your Hub now?"),
        el("div", { class: "kid-sub" }, `${other.device ? `${other.device} follows another copy of it${where}, which` : `Another copy of it${where}`} took over on ${new Date(other.since * 1000).toLocaleDateString()}. Until you choose, this Hub makes no changes, and computers keep the limits they have.`),
        el("div", { class: "kid-sub mt-8" }, "If this is your Hub, choose it here, and the other copy stops. If the other one is, leave this as it is."),
        setup.pin_configured ? null : el("div", { class: "kid-sub mt-8" }, `This Hub has no Parent PIN, so only ${setup.owner?.display_name || "its owner"} can choose it, signed in over Tailscale.`),
        el("form", { class: "inline-form mt-8", onSubmit: (e) => { e.preventDefault(); act("POST", "/api/hub/use", { pin: pin.value.trim() }, "This is your Hub. Computers follow it at their next sync."); } },
          setup.pin_configured ? pin : null, submitBtn("Use This Hub", "hot"))
      ));
    }

    const otherOn = state.overview.other_copy_on;
    if (otherOn) {
      out.push(el("div", { class: "card hotp other-copy-on" },
        makeEyebrow("Two Hubs", "Check the other computer"),
        el("div", { class: "row-title" }, `${otherOn} hasn't stopped yet`),
        el("div", { class: "kid-sub" }, "This is your Hub, but it can't reach the other one. If that one is on, both can change rules. Switch it off, or connect it to the same network as this computer. Then it stops by itself and this message goes away."),
        el("div", { class: "btn-row mt-10" }, btn("It Stays Off", "", () => act("POST", "/api/hub/other-is-off", {}, "Thanks. If it comes back, Vesper stops it.")))
      ));
    }

    const pinField = () => el("input", { type: "password", inputmode: "numeric", autocomplete: "off", "aria-label": "Parent PIN", placeholder: "Parent PIN", required: "true" });
    const { moved, moved_here: movedHere } = state.overview;
    if (moved) {
      const pin = pinField();
      const erasePin = pinField();
      const here = moved.children_here || [];
      const url = location.protocol === "https:" ? moved.tailscale_url || moved.lan_url : moved.lan_url || moved.tailscale_url;
      out.push(el("div", { class: "card hotp hub-moved" },
        makeEyebrow("Your Hub", "Moved"),
        el("div", { class: "row-title" }, `Vesper has moved to ${moved.computer}`),
        el("div", { class: "kid-sub" }, "What you see here is from before the move, and this computer makes no changes. Leave it on until Vesper there no longer lists devices that still have to follow."),
        el("div", { class: "btn-row mt-10" }, el("a", { class: "btn hot", href: url }, "Open Vesper There")),
        el("details", { class: "mt-10" },
          el("summary", null, `Is ${moved.computer} broken?`),
          el("div", { class: "kid-sub mt-8" }, `This computer can be your Hub again. Changes made since the move are lost, and computers come back by themselves. Vesper on ${moved.computer} stops as soon as this computer reaches it. Until then, keep it switched off, or both can change rules.`),
          el("form", { class: "inline-form mt-8", onSubmit: (e) => { e.preventDefault(); act("POST", "/api/hub/take-back", { pin: pin.value.trim() }, "This is your Hub again."); } },
            setup.pin_configured ? pin : null, submitBtn("Take Charge Again", ""))
        ),
        el("details", { class: "mt-10", ...(state.eraseProblem ? { open: "true" } : {}) },
          el("summary", null, "Has every device followed?"),
          el("div", { class: "kid-sub mt-8" }, "Then you can erase Vesper's data on this computer. It can't be your Hub again after that, and a device that hasn't followed must be paired again."),
          here.length ? el("div", { class: "kid-sub mt-8" }, `${here.join(" and ")} ${here.length > 1 ? "have" : "has"} an account here, with no limits from when you erase it until you connect this computer in Vesper on ${moved.computer}.`) : null,
          moved.pinned ? el("div", { class: "kid-sub mt-8" }, "After you erase it, remove --sync-role hub from Vesper's settings on this computer. Until then it stays an empty second Hub, and you can't connect it as a child's computer.") : null,
          el("div", { class: "kid-sub mt-8" }, "Traces stay on the disk. Before you give this computer away, wipe the whole disk."),
          state.eraseProblem ? el("div", { class: "kid-sub mt-8 erase-problem", role: "alert", style: "color:var(--danger)" }, state.eraseProblem) : null,
          el("form", { class: "inline-form mt-8", onSubmit: async (e) => {
            e.preventDefault();
            try {
              await api("POST", "/api/hub/erase", { pin: erasePin.value.trim() });
              location.href = url;
            } catch (err) { state.eraseProblem = err.message; renderCurrentTab(); }
          } }, setup.pin_configured ? erasePin : null, submitBtn("Erase This Old Hub", "danger"))
        )
      ));
    }

    const devices = state.overview.sync?.devices || [];
    for (const m of moved ? [] : state.overview.moves || []) {
      const pin = pinField();
      const decide = (approve) => act("POST", `/api/moves/${enc(m.request_id)}`, { approve, pin: pin.value.trim() || undefined }, approve ? `Moving to ${m.computer}. This takes about a minute.` : `Refused ${m.computer}`);
      const tablets = devices.filter((d) => d.platform === "android").map((d) => d.device_name);
      const old = devices.filter((d) => d.platform !== "android" && d.role !== "hub" && semverNewer(state.overview.version, d.version)).map((d) => d.device_name);
      out.push(el("div", { class: "card hotp hub-move" },
        makeEyebrow("Move Your Hub", "Is this you?"),
        el("div", { class: "row-title" }, `${m.computer} wants to become your Hub`),
        el("div", { class: "kid-sub" }, "Everything on this computer's Vesper moves there: children, limits, history and sign-ins. Move only if you started this and that computer shows the same code:"),
        el("div", { class: "sign-in-code mono" }, `${m.code.slice(0, 3)} ${m.code.slice(3)}`),
        old.length ? el("div", { class: "kid-sub mb-10" }, `First update ${old.join(", ")} in Setup → System Maintenance, or pair ${old.length > 1 ? "them" : "it"} again after the move.`) : null,
        tablets.length ? el("div", { class: "kid-sub mb-10" }, `${tablets.join(", ")} can't follow by itself yet. Pair ${tablets.length > 1 ? "them" : "it"} again after the move.`) : null,
        el("form", { class: "inline-form", onSubmit: (e) => { e.preventDefault(); decide(true); } },
          setup.pin_configured ? pin : null, submitBtn("Move", "hot"), btn("Refuse", "", () => decide(false)))
      ));
    }

    // Shown on the new Hub until every device has synced with it.
    const toFollow = movedHere ? devices.filter((d) => d.role !== "hub" && !(Date.parse(d.last_seen) / 1000 > movedHere.since)) : [];
    if (toFollow.length) {
      out.push(el("div", { class: "card hub-following" },
        makeEyebrow("Your Hub Moved Here", `${toFollow.length} still to follow`),
        el("div", { class: "row-title" }, `Waiting for ${toFollow.map((d) => d.device_name).join(", ")}`),
        el("div", { class: "kid-sub" }, "Leave the old Hub computer on until this disappears. Computers follow by themselves once they are on, and keep their limits until then. Tablets have to be paired again. Then remove the old entry in Setup → Kid's Computers.")
      ));
    }

    // A backup also allows devices that were removed after it was made, such as a lost laptop.
    const allowed = state.overview.restored_at && !moved && !other ? devices.filter((d) => d.role !== "hub") : [];
    if (allowed.length) {
      out.push(el("div", { class: "card hotp hub-restored" },
        makeEyebrow("Restored From a Backup", "Check your devices"),
        el("div", { class: "row-title" }, "Do you still use all of these?"),
        el("div", { class: "kid-sub mb-10" }, "Vesper allows every device it knew when the backup was made, even one you removed since. Remove any that you no longer have or don't recognize. Devices added after the backup have to be paired again."),
        ...allowed.map((d) => el("div", { class: "list-row" },
          el("div", null, el("div", { class: "row-title" }, d.device_name), el("div", { class: "kid-sub" }, `Last seen ${fmtAuditTime(d.last_seen)}`)),
          confirmBtn("confirmRemoveDevice", d.device_id, "Remove", "danger sm", "Confirm Remove",
            () => act("DELETE", `/api/sync/devices/${enc(d.device_id)}`, undefined, `Removed ${d.device_name}`, { onSuccess: () => { state.confirmRemoveDevice = ""; } })))),
        el("div", { class: "btn-row mt-10" }, btn("These Are All Ours", "hot", () => act("POST", "/api/hub/devices-checked", {}, "Thanks. Vesper keeps these devices.")))
      ));
    }

    for (const s of state.overview.sign_ins || []) {
      const decide = (approve) => act("POST", `/api/sign-ins/${enc(s.request_id)}`, { approve }, approve ? `${s.computer} can now manage Vesper` : `Refused ${s.computer}`);
      out.push(el("div", { class: "card hotp sign-in" },
        makeEyebrow("Parent Sign-In", "Is this you?"),
        el("div", { class: "row-title" }, `${s.computer} wants to manage Vesper as a parent`),
        el("div", { class: "kid-sub" }, "Allow it only if you started this and that computer shows the same code:"),
        el("div", { class: "sign-in-code mono" }, `${s.code.slice(0, 3)} ${s.code.slice(3)}`),
        el("div", { class: "btn-row" }, btn("Allow", "hot", () => decide(true)), btn("Refuse", "", () => decide(false)))
      ));
    }

    const unreadable = (state.overview.sync?.devices || []).filter((d) => d.sessions_unreadable).map((d) => d.device_name);
    if (setup.sessions_error) unreadable.unshift("the Hub computer");
    for (const name of unreadable) {
      out.push(el("div", { class: "card hotp sign-ins-unread" },
        makeEyebrow("Limits Not Working", "Needs fixing"),
        el("div", { class: "row-title" }, `Vesper can't tell who is signed in on ${name}`),
        el("div", { class: "kid-sub" }, "Time limits, bedtime and Lock may not work there until this is fixed, whatever the cards below say."),
        el("div", { class: "kid-sub mt-8" }, "Restart that computer. If this message stays, run ", el("code", { class: "mono" }, "sudo vesperctl doctor"), " there to see why.")
      ));
    }

    for (const { username, display_name } of kids.filter((k) => k.hub_admin).map((k) => k.status.child)) {
      out.push(el("div", { class: "card hotp hub-admin" },
        makeEyebrow("Administrator Account", "Needs fixing"),
        el("div", { class: "row-title" }, `${display_name} can change Vesper's rules`),
        el("div", { class: "kid-sub" }, "The account ", el("code", { class: "mono" }, username), ` on the Hub computer is an administrator. Vesper takes ${display_name} for a parent there, and ${display_name} can also turn Vesper off.`),
        el("div", { class: "kid-sub mt-8" }, "To fix it, take the account out of the groups wheel, sudo and vesper-admin on the Hub. First check that a parent's account there is still an administrator. Vesper won't change accounts itself.")
      ));
    }

    for (const { device_name, admin_children } of state.overview.sync?.devices || []) {
      for (const { username, display_name } of kids.map((k) => k.status.child).filter((c) => admin_children?.includes(c.username))) {
        out.push(el("div", { class: "card hotp device-admin" },
          makeEyebrow("Administrator Account", "Needs fixing"),
          el("div", { class: "row-title" }, `${display_name} can turn Vesper off on ${device_name}`),
          el("div", { class: "kid-sub" }, "The account ", el("code", { class: "mono" }, username), " there is an administrator. Time limits still apply while Vesper runs."),
          el("div", { class: "kid-sub mt-8" }, "To fix it, first make sure that a parent has an administrator account on that computer. Then take your child's account there out of the groups wheel, sudo and vesper-admin. Vesper won't change accounts itself.")
        ));
      }
    }

    const inputGroups = [
      ...kids.filter((k) => k.hub_input_group).map((k) => [k.status.child, "the Hub computer"]),
      ...(state.overview.sync?.devices || []).flatMap((d) => kids.map((k) => k.status.child).filter((c) => d.input_children?.includes(c.username)).map((c) => [c, d.device_name])),
    ];
    for (const [{ username, display_name }, computer] of inputGroups) {
      out.push(el("div", { class: "card hotp input-group" },
        makeEyebrow("Keyboard Access", "Needs fixing"),
        el("div", { class: "row-title" }, `${display_name} can read every key typed on ${computer}`),
        el("div", { class: "kid-sub" }, "The account ", el("code", { class: "mono" }, username), " there gets this from the group ", el("code", { class: "mono" }, "input"), "."),
        el("div", { class: "kid-sub mt-8" }, "To fix it, ", ...inputGroupFix(username, computer), " Vesper won't change accounts itself.")
      ));
    }

    for (const { hub_root_access: access, status: { child: { username, display_name } } } of kids) {
      const account = [" the account ", el("code", { class: "mono" }, username), " on the Hub computer"];
      if (access?.result === "found") out.push(el("div", { class: "card hotp root-access" },
        makeEyebrow("Administrator Account", "Needs fixing"),
        el("div", { class: "row-title" }, `${display_name} can still become an administrator`),
        el("div", { class: "kid-sub" }, "With", ...account, `, ${display_name} can turn Vesper off, through:`),
        el("ul", { class: "kid-sub" }, ...access.ways.map((way) => el("li", null, way))),
        el("div", { class: "kid-sub mt-8" }, "To fix it, take these away from the account on the Hub. First check that a parent's account there is still an administrator. Vesper won't change accounts itself.")
      ));
      if (access?.result === "unknown") out.push(el("div", { class: "card root-access" },
        makeEyebrow("Administrator Account", "Couldn't check"),
        el("div", { class: "row-title" }, `Vesper couldn't check whether ${display_name} can become an administrator`),
        el("div", { class: "kid-sub" }, "This is about", ...account, `: ${access.why}`)
      ));
    }

    if (unclaimed.length > 0) {
      out.push(el("div", { class: "card hotp" },
        el("div", { class: "card-head", style: "margin-bottom:6px;" },
          el("div", null,
            makeEyebrow("New Kid's Computer Found", `${unclaimed.length} ready to claim`),
            el("div", { class: "kid-sub" }, "Click Claim to pop up a 6-digit code & Accept button on the kid's computer.")
          ),
          btn("Scan", "sm", scanForKidComputers)
        ),
        ...unclaimed.map((u) => renderUnclaimedRow(u, renderOverview))
      ));
    }

    const pcCard = thisPcUpdateCard(renderOverview);
    if (pcCard) out.push(pcCard);
    const maintDevs = state.overview.maint?.devices || [];
    const release = state.overview.maint?.release;
    const updateCard = (cls, eyebrow, title, sub, action) => out.push(el("div", { class: `card ${cls}` },
      el("div", { class: "card-head", style: "margin-bottom:0;align-items:center;flex-wrap:wrap;" },
        el("div", { style: "min-width:0;flex:1 1 260px;cursor:pointer;", onClick: () => navigate("settings/maint"), title: "Open System Maintenance" },
          eyebrow, el("div", { class: "row-title", style: "margin-top:4px;" }, title), el("div", { class: "kid-sub" }, sub)),
        action)));
    const updateAll = (label, cls, toast) => btn(label, cls, () => act("POST", "/api/maint/update-all", { only_outdated: true }, toast));
    if (release?.update_available && release.latest_version) {
      const ready = maintDevs.filter(canUpdateNow);
      const localDev = maintDevs.find((d) => d.is_local);
      updateCard("hotp", makeEyebrow("Vesper Update Available", `v${release.latest_version}`), `Vesper v${release.latest_version} is ready`,
        localDev && isDockerHost(localDev)
          ? `The Hub is on v${release.current_version} and runs in Docker, so update it on its server. The command is in Setup → 04 · System Maintenance.`
        : ready.length === 0 && localDev && isSelfManagedHost(localDev)
          ? `Hub (${localDev.device_name || "this host"}) is on v${release.current_version} (NixOS — update via system config).`
          : `Running v${release.current_version} · Signed update via ${release.source || "pkg.deusvult.dev"}. Only Vesper is updated.`,
        maintDevs.some((d) => d.active_job_id) ? btn((state.overview.maint?.jobs || []).some((j) => j.waits_for) ? "Update Waiting…" : "Updating…", "sm", () => navigate("settings/maint"))
          : ready.length > 0 ? updateAll(ready.length > 1 ? `Update All (${ready.length} PCs)` : updateLabel(ready), "hot sm", `Queued Vesper v${release.latest_version} update`)
            : btn("Details", "sm", () => navigate("settings/maint")));
    } else {
      const ready = maintDevs.filter((d) => !d.is_local && canUpdateNow(d));
      if (ready.length > 0) updateCard("subtle-notice", makeEyebrow("Vesper Updates", `${ready.length} machine${ready.length === 1 ? "" : "s"} ready`),
        ready.map((d) => d.device_name).join(", "), "These machines run an older Vesper. Only Vesper is updated.",
        updateAll(`Update All (${ready.length})`, "sm", `Queued updates on ${ready.length} machine(s)`));
    }

    if (reqs.length > 0) {
      out.push(makeEyebrow("Needs Attention", `${reqs.length} pending`));
      for (const r of reqs) out.push(renderRequestCard(r));
      out.push(el("div", { style: "height:14px;" }));
    }
    const fmtChildMeta = (child, activeDevName) => {
      const devices = state.overview.sync?.devices || [];
      const devMatch = activeDevName || devices.find((d) =>
        (d.local_users || []).some((u) => u.username === child.username)
        || (d.active_users || []).includes(child.username)
      )?.device_name;
      if (child.uid >= 1000000) {
        return `@${child.username} · ${devMatch ? `on ${devMatch}` : "remote device"}`;
      }
      return `@${child.username} · uid ${child.uid}${activeDevName ? ` · on ${activeDevName}` : ""}`;
    };

    const enrolledSet = new Set(kids.map((k) => k.status.child.username));
    const ownerUser = setup.owner?.username || "";
    const pairedUnenrolled = (state.overview.sync?.devices || []).flatMap((d) =>
      (d.local_users || [])
        .filter((u) => u.username && !enrolledSet.has(u.username) && u.username.toLowerCase() !== ownerUser.toLowerCase())
        .map((u) => ({ device: d, user: u }))
    );
    if (kids.length === 0 && pairedUnenrolled.length > 0) {
      out.push(el("div", { class: "card hotp" },
        el("div", { class: "card-head", style: "margin-bottom:8px;" },
          el("div", null,
            makeEyebrow("Paired Computer Ready", `${pairedUnenrolled.length} account${pairedUnenrolled.length === 1 ? "" : "s"} detected`),
            el("div", { class: "kid-name" }, "Enroll Your Kid's Account"),
            el("div", { class: "kid-sub" }, "Click once to create the child profile on this Hub and sync schedules to their computer automatically.")
          )
        ),
        presetChips(renderOverview),
        el("div", { class: "btn-row mt-10" },
          ...pairedUnenrolled.map(({ device, user }) =>
            btn(`+ Enroll ${user.display_name || user.username} (@${user.username} on ${device.device_name}${user.admin ? ", administrator" : ""})`, "hot sm", () =>
              enrollChildWithPreset(user.username, user.display_name || user.username, state.enrollPreset, device))
          )
        )
      ));
    }

    if (kids.length === 0 && unclaimed.length === 0 && pairedUnenrolled.length === 0 && !foundHub(setup)) {
      const lanOn = Boolean(setup.web_access?.lan_enabled);
      const tsOn = Boolean(setup.tailscale?.serve_active);
      out.push(el("div", { class: "card" },
        el("div", { class: "card-head", style: "margin-bottom:8px;" },
          el("div", null,
            makeEyebrow("Kid's Computers", "1-Click Claim"),
            el("div", { class: "kid-name" }, "Connect a Kid's Computer"),
            el("div", { class: "kid-sub" }, "Run this in a terminal on your kid's computer, from a parent's account. It works on every Linux that Vesper supports. The computer then appears right here.")
          ),
          btn("Scan", "sm", scanForKidComputers)
        ),
        codeLine(INSTALL_CMD, "Install command copied", "Copy", "mb-10"),
        el("div", { class: "btn-row gap-6" },
          makePill(tsOn ? "ok" : "", tsOn ? "Tailscale Discovery: ON" : "Tailscale Discovery: OFF"),
          makePill(lanOn ? "ok" : "warn", lanOn ? "Home Wi-Fi Discovery: ON" : "Home Wi-Fi Discovery: OFF"),
          btn("Configure in Setup →", "sm ml-auto", () => navigate("settings/access"))
        ),
        homeWifiHelp(setup)
      ));
    }
    const needsCoreSetup = !prog.ownerDone || !prog.pinDone || (!prog.tsDone && !setup.web_access?.lan_enabled);
    if (needsCoreSetup) out.push(foundHub(setup) ? renderFoundHubCard(foundHub(setup)) : renderSetupWizardCard());
    if (kids.length === 0) { mountKeepScroll(root, out); return; }

    const anyLocked = kids.some((k) => k.status?.access?.lock_reason === "manual_lock");
    const allHoliday = kids.every((k) => k.status?.holiday_today);
    const doPause = (minutes, reason) => act("POST", "/api/family/pause", { minutes, reason },
      reason ? `Pausing all kids (${reason})` : minutes ? `Pausing all kids for ${minutes}m` : "Pausing all kids");

    out.push(el("div", { class: "section-head" },
      makeEyebrow("Household", `${kids.length} enrolled`),
      el("div", { class: "btn-row gap-6" },
        btn(allHoliday ? "No School: ON" : "No School Today", allHoliday ? "ok sm" : "sm",
          () => act("POST", "/api/family/holiday", { enabled: !allHoliday }, !allHoliday ? "No School Today enabled (weekend schedule)" : "Returned to regular weekday schedule"),
          { title: "Use weekend schedule for today only without editing saved weekday rules" }),
        btn("Dinner (1h)", "sm", () => doPause(60, "Dinner")),
        anyLocked
          ? btn("Resume All", "hot sm", () => act("POST", "/api/family/resume", {}, "Resuming all kids"))
          : btn("Pause All", "danger sm", () => doPause(null, "Family Time"))
      )
    ));

    const rewardPresets = setup.reward_presets || [];
    const kidRank = (item) => {
      const st = item.status, access = st.access;
      if (!access.allowed) return 0;
      if (st.online && !st.session_locked && !st.idle) return 1;
      if (st.online) return 2;
      return 3;
    };
    const sortedKids = [...kids].sort((a, b) =>
      (kidRank(a) - kidRank(b)) || a.status.child.display_name.localeCompare(b.status.child.display_name)
    );
    // Opens one panel on a child's card, or closes it, and closes the others.
    const togglePanel = (key, username, inMoreMenu) => {
      const next = state[key] === username ? "" : username;
      state.focusPickerKid = state.appGrantPickerKid = state.bankPickerKid = "";
      if (!inMoreMenu) state.kidMoreMenu = "";
      state[key] = next;
      renderOverview();
    };
    const GRANTS = [[15, "+15m", "15 minutes", "ok sm"], [30, "+30m", "30 minutes", "ok sm"], [60, "+1h", "1 hour", "sm"]];
    const grid = el("div", { class: "grid" });
    for (const item of sortedKids) {
      const st = item.status, child = st.child, access = st.access, wp = item.web_policy || {};
      let pillKind = "", pillText = "Offline";
      if (!access.allowed) {
        pillKind = "danger";
        pillText = access.lock_reason === "outside_allowed_hours" ? "Downtime" : "Time's Up";
      } else if (st.online) {
        pillKind = access.warning_level !== "none" ? "warn" : "ok";
        pillText = st.session_locked ? "Screen Locked" : st.idle ? "Idle" : "Active";
      }
      const lock = lockProgress(st);
      if (lock.pill) [pillKind, pillText] = lock.pill;

      const isUnlimitedDaytime = access.daily_limit_secs === null || access.daily_limit_secs === undefined;
      const isBedtimeGrant = (!access.allowed && access.lock_reason === "outside_allowed_hours") || (isUnlimitedDaytime && access.limited_by_window);
      const isNoTimeCapAtAll = isUnlimitedDaytime && !access.limited_by_window && access.allowed;
      const totalBudget = (access.daily_limit_secs || 0) + (access.bonus_secs_today || 0);
      const pct = totalBudget > 0 ? Math.min(100, Math.round((access.active_secs_today / totalBudget) * 100)) : 0;
      const fillClass = !access.allowed ? "progress-fill danger" : access.warning_level !== "none" ? "progress-fill warn" : "progress-fill";
      const topApps = (st.app_usage_today || []).slice(0, 3);
      const focusMode = st.focus_mode?.active ? st.focus_mode : null;
      const uEnc = enc(child.username);

      const shortRuleName = (al) => {
        const category = String(al.match_value || "").toLowerCase();
        if (al.match_type === "category" && CATEGORY_LABELS.has(category)) return titleCaseToken(category);
        return al.label;
      };
      const unlimitedRuleParts = [];
      const appLimits = Array.isArray(st.active_app_limits) && st.active_app_limits.length > 0
        ? st.active_app_limits
        : (item.app_rules || []).filter((r) => r.action !== "allow" || r.allowed_day_mask || r.allowed_window).map((r) => ({
            label: r.label,
            match_type: r.match_type,
            match_value: r.match_value,
            action: r.action,
            allowed_now: r.action !== "block",
            remaining_secs: r.daily_limit_mins ? r.daily_limit_mins * 60 : null,
          }));
      const blockedNames = [];
      for (const al of appLimits) {
        if (!al.allowed_now && al.members) unlimitedRuleParts.push("Fun time used up");
        else if (!al.allowed_now) blockedNames.push(shortRuleName(al));
        else if (al.remaining_secs !== null && al.remaining_secs !== undefined && unlimitedRuleParts.length < 2) {
          unlimitedRuleParts.push(`${shortRuleName(al)} ${fmtSecs(al.remaining_secs)} left`);
        }
      }
      if (blockedNames.length === 1) unlimitedRuleParts.unshift(`${blockedNames[0]} blocked`);
      else if (blockedNames.length === 2) unlimitedRuleParts.unshift(`${blockedNames[0]} & ${blockedNames[1]} blocked`);
      else if (blockedNames.length > 2) unlimitedRuleParts.unshift(`${blockedNames[0]}, ${blockedNames[1]} +${blockedNames.length - 2} blocked`);
      const webRuleCount = st.active_web_rules_count ?? (item.web_rules || []).length;
      if (webRuleCount > 0) unlimitedRuleParts.push(`${webRuleCount} site${webRuleCount === 1 ? "" : "s"}`);
      const unlimitedSummaryText = unlimitedRuleParts.length > 0
        ? unlimitedRuleParts.join(" · ")
        : "No app/site blocks yet →";
      const unlimitedTagText = access.allowed
        ? "Open Daytime"
        : (access.lock_reason === "outside_allowed_hours" ? "Downtime" : "Paused");

      const doGrant = (minutes, reasonText) => act("POST", `/api/kids/${uEnc}/grant`, {
        minutes,
        kind: isBedtimeGrant ? "downtime_bypass" : "screen_time",
        reason: reasonText || "Granted from Parent PWA",
      }, isBedtimeGrant
        ? `Extended bedtime +${minutes}m for ${child.display_name}${reasonText ? ` (${reasonText})` : ""}`
        : `Granted +${minutes}m to ${child.display_name}${reasonText ? ` (${reasonText})` : ""}`);

      const focusPauseBox = makeCheckbox(state.focusPauseBudget !== false, "Pause daily play-budget burn during Focus");
      focusPauseBox.input.addEventListener("change", () => { state.focusPauseBudget = focusPauseBox.input.checked; });

      const remotePc = remotePcInUse(child.username);
      const activeRemote = remoteAccess(child.username)?.active_session;
      const reqCooldown = requestCooldownInfo(child.username, st.request_eligibility);

      const schedStatLabel = access.allowed && access.limited_by_window && access.window_ends_at
        ? `Bedtime ${access.window_ends_at}`
        : (access.allowed && isUnlimitedDaytime ? "Daily Limit" : "Remaining");
      const schedStatColor = !access.allowed
        ? "color:var(--danger);"
        : (access.warning_level !== "none" ? "color:var(--warn);" : (isUnlimitedDaytime ? "color:var(--ok);" : "color:var(--o1);"));
      const schedStatTitle = access.allowed && isUnlimitedDaytime && access.window_ends_at
        ? `Unlimited general daytime until bedtime (${access.window_ends_at}) — click to edit schedule`
        : (access.allowed && access.limited_by_window && access.window_ends_at
          ? `Remaining until bedtime (${access.window_ends_at}) — click to edit schedule`
          : `Edit ${child.display_name}'s daily schedule & bedtime`);

      grid.appendChild(el("div", { class: !access.allowed ? "card hotp" : "card" },
        el("div", { class: "card-head" },
          el("div", { class: "kid-id clickable", onClick: () => navigate(`activity/${uEnc}`), title: `View ${child.display_name}'s 7-day activity & reports` },
            el("div", { class: "avatar" }, initials(child.display_name)),
            el("div", null,
              el("div", { class: "kid-name" }, child.display_name),
              el("div", { class: "kid-sub mono" }, fmtChildMeta(child, st.active_device_name))
            )
          ),
          el("div", { class: "btn-row gap-6" },
            st.time_bank_mins > 0 ? makePill("ok", `Bank ${st.time_bank_mins}m`) : null,
            st.holiday_today ? makePill("ok", "No School") : null,
            focusMode ? el("span", { class: "pill plan clickable", onClick: () => navigate(`rules/${uEnc}/focus`), title: "Manage Focus Mode & schedules" }, el("i"), `${focusMode.reason ? `Focus: ${focusMode.reason}` : "Focus Mode"}${focusMode.scheduled ? " (Auto)" : ""}`) : null,
            reqCooldown ? el("span", {
              class: "pill warn clickable",
              onClick: () => navigate("requests"),
              title: reqCooldown.summaryLine,
            }, el("i"), reqCooldown.pillText) : null,
            activeRemote ? makePill("warn", `${activeRemote.guardian_name} viewing`) : null,
            makePill(pillKind, pillText)
          )
        ),
        ...lock.notes.map((note) => el("div", { class: "kid-sub mb-10" }, note)),
        el("div", { class: "stats-row" },
          el("div", { class: "stat clickable", onClick: () => navigate(`activity/${uEnc}`), title: `View ${child.display_name}'s 7-day screen time` }, el("div", { class: "stat-label" }, "Used"), el("div", { class: "stat-value" }, fmtSecs(access.active_secs_today))),
          el("div", { class: "stat clickable", onClick: () => navigate(`rules/${uEnc}/schedule`), title: schedStatTitle }, el("div", { class: "stat-label" }, schedStatLabel), el("div", { class: "stat-value", style: schedStatColor }, fmtSecs(access.remaining_secs))),
          el("div", { class: "stat clickable", onClick: () => navigate(`rules/${uEnc}/web`), title: (() => {
            const rc = (item.web_rules || []).length;
            return wp.enabled && wp.dns_server
              ? `Custom DNS (${wp.dns_server}) · ${rc} website rule${rc === 1 ? "" : "s"}`
              : `Router / Network DNS · ${rc} website rule${rc === 1 ? "" : "s"}`;
          })() }, el("div", { class: "stat-label" }, "Web Filter"), (() => {
            const ruleCnt = (item.web_rules || []).length;
            const label = wp.enabled && wp.dns_server
              ? wp.dns_server
              : (ruleCnt > 0 ? `Router · ${ruleCnt}` : "Router DNS");
            const active = Boolean((wp.enabled && (wp.dns_server || wp.block_doh_dot)) || wp.apply_browser_policies || ruleCnt > 0);
            return el("div", { class: "stat-value mono", style: `font-size:13.5px;color:${active ? "var(--ok)" : "var(--mute)"};` }, label);
          })())
        ),
        isUnlimitedDaytime
          ? el("div", {
              class: access.allowed ? "unlimited-strip" : "unlimited-strip paused",
              onClick: () => (appLimits.length > 0 ? togglePanel("appGrantPickerKid", child.username) : navigate(`rules/${uEnc}/apps`)),
              title: appLimits.length > 0
                ? `Click to grant temporary game/app time or manage rules for ${child.display_name}`
                : (access.allowed
                  ? `Open daytime (no daily cap) — click to add app, game & website rules for ${child.display_name}`
                  : `${pillText} (unlimited daytime when open) — click to manage rules for ${child.display_name}`),
            },
              el("span", { class: "unlimited-tag" }, unlimitedTagText),
              el("span", { class: "unlimited-rules" }, appLimits.length > 0
                ? `${unlimitedSummaryText} ${state.appGrantPickerKid === child.username ? "▴" : "▾"}`
                : unlimitedSummaryText)
            )
          : el("div", { class: "progress-track" }, el("div", { class: fillClass, style: `width:${pct}%` })),
        topApps.length > 0 ? el("div", { style: "margin-bottom:14px;" }, ...topApps.map((a) => el("div", { class: "list-row clickable", onClick: () => navigate(`rules/${uEnc}/apps`), title: `Manage app rules for ${child.display_name}` }, el("span", { style: "font-size:13px;" }, a.app_label), el("span", { class: "mono", style: "font-size:12.5px;color:var(--mute);" }, fmtSecs(a.active_secs))))) : null,
        el("div", { class: "btn-row kid-actions" },
          ...GRANTS.map(([m, lbl, , cls]) => btn(lbl, cls, () => doGrant(m), {
            disabled: isNoTimeCapAtAll, title: isNoTimeCapAtAll ? "No daily cap or bedtime set" : isBedtimeGrant ? `Extend bedtime by ${lbl}` : `Grant ${lbl} screen time`,
          })),
          btn(focusMode ? "End Focus" : "Focus", focusMode ? "hot sm" : "sm", () => {
            if (focusMode) act("POST", `/api/kids/${uEnc}/focus`, { minutes: null, pause_budget: false }, `Ended Focus Mode for ${child.display_name}`);
            else togglePanel("focusPickerKid", child.username);
          }, { title: focusMode ? "End Homework / Focus Mode" : "Start Homework / Focus Mode (blocks games & chat)" }),
          btn(access.lock_reason === "manual_lock" ? "Unlock" : "Lock", access.lock_reason === "manual_lock" ? "hot sm" : "danger sm", () => {
            const ep = access.lock_reason === "manual_lock" ? "unlock" : "lock";
            act("POST", `/api/kids/${uEnc}/${ep}`, {}, `${ep === "lock" ? "Locking" : "Unlocking"} ${child.display_name}`);
          }),
          btn(state.kidMoreMenu === child.username ? "Less ▴" : "More ▾", state.kidMoreMenu === child.username ? "chip selected sm" : "sm", () => togglePanel("kidMoreMenu", child.username), { title: "App Time, Rewards, Time Bank, No School & Remote Assist" }),
          btn("Rules →", "sm ml-auto", () => navigate(`rules/${uEnc}`))
        ),
        state.kidMoreMenu === child.username
          ? el("div", { class: "sub-box" },
              el("div", { class: "btn-row gap-6" },
                appLimits.length > 0 ? btn("App Time…", state.appGrantPickerKid === child.username ? "hot sm" : "ok sm", () => togglePanel("appGrantPickerKid", child.username, true), { title: `Grant temporary access to blocked or limited games & apps for ${child.display_name}` }) : null,
                ...rewardPresets.slice(0, 3).map((rp) => btn(`${rp.label} +${rp.minutes}m`, "chip sm", () => doGrant(rp.minutes, rp.label), { title: `Grant +${rp.minutes}m (${rp.label})` })),
                btn(st.time_bank_mins > 0 ? `Bank (${st.time_bank_mins}m)…` : "Time Bank…", st.time_bank_mins > 0 ? "ok sm" : "sm", () => togglePanel("bankPickerKid", child.username, true), { title: "Award earned chore/allowance minutes to this child's self-redeemable Time Bank" }),
                btn(st.holiday_today ? "No School ✓" : "No School", st.holiday_today ? "ok sm" : "sm",
                  () => act("POST", `/api/kids/${uEnc}/holiday`, { enabled: !st.holiday_today }, !st.holiday_today ? `${child.display_name}: using weekend schedule today` : `${child.display_name}: regular weekday schedule`),
                  { title: "Use weekend schedule for today only" }),
                st.remote_enabled && remotePc ? (remotePc.problem
                  ? btn("Set Up Screen Assist", "sm", () => navigate("settings/gliff"), { title: remotePc.problem })
                  : onTouchDevice() ? null : viewBtn(activeRemote ? "Viewing" : "View Screen", activeRemote ? "hot sm" : "sm", child.username)) : null
              )
            )
          : null,
        state.appGrantPickerKid === child.username && appLimits.length > 0
          ? el("div", { class: "sub-box app-grant-box" },
              el("div", { class: "btn-row mb-8", style: "align-items:center;" },
                el("div", { class: "kid-sub", style: "font-weight:500;" }, `Temporary Game & App Time for ${child.display_name}:`),
                btn("Manage Rules →", "sm ml-auto", () => navigate(`rules/${uEnc}/apps`)),
                btn("Close", "sm", () => { state.appGrantPickerKid = ""; renderOverview(); })
              ),
              ...appLimits.map((al) => {
                const targetKey = appRuleTargetKey(al);
                const statusText = !al.allowed_now
                  ? (al.action === "block" ? "Blocked" : (al.daily_limit_secs > 0 && al.used_secs_today >= al.daily_limit_secs ? "Limit reached" : "Paused today"))
                  : (al.remaining_secs !== null && al.remaining_secs !== undefined ? `${fmtSecs(al.remaining_secs)} left` : "Allowed");
                const statusColor = !al.allowed_now ? "var(--warn)" : "var(--ok)";
                return el("div", { class: "list-row app-grant-row" },
                  el("div", { style: "min-width:0;" },
                    el("div", { style: "font-size:13px;font-weight:500;" }, al.label),
                    el("div", { class: "kid-sub mono", style: `color:${statusColor};` }, statusText)
                  ),
                  el("div", { class: "btn-row gap-6" },
                    ...GRANTS.map(([m, lbl, long, cls]) => btn(lbl, cls, () => grantApp(child, al.label, targetKey, m), { title: `Unlock ${al.label} for ${long}` }))
                  )
                );
              }),
              Array.isArray(st.requestable_games) && st.requestable_games.length > 0
                ? el("div", { style: "margin-top:10px;padding-top:10px;border-top:1px solid var(--line);" },
                    el("div", { class: "kid-sub mb-8" }, "Or unlock one installed game (+30m):"),
                    el("div", { class: "btn-row gap-6" },
                      ...st.requestable_games.slice(0, 8).map((g) =>
                        btn(
                          g.allowed_now && g.remaining_secs > 0 ? `${g.label} (${fmtSecs(g.remaining_secs)})` : `${g.label} +30m`,
                          g.allowed_now ? "ok sm" : "chip sm",
                          () => grantApp(child, g.label, g.app_key, 30),
                          { title: `Grant +30m temporary access to ${g.label} only` }
                        )
                      )
                    )
                  )
                : null
            )
          : null,
        !focusMode && state.focusPickerKid === child.username
          ? el("div", { class: "sub-box" },
              el("div", { class: "kid-sub mb-8", style: "font-weight:500;" }, "Start Homework / Focus Mode (blocks games & chat):"),
              el("div", { class: "btn-row mb-8" },
                ...[[30, "30m"], [45, "45m"], [60, "1h"], [120, "2h"]].map(([m, lbl]) => btn(lbl, "hot sm", () =>
                  act("POST", `/api/kids/${uEnc}/focus`, { minutes: m, pause_budget: state.focusPauseBudget !== false, reason: "Homework" },
                    `Focus Mode active (${m}m) for ${child.display_name}`, { onSuccess: () => { state.focusPickerKid = ""; } })
                )),
                btn("Cancel", "sm ml-auto", () => { state.focusPickerKid = ""; renderOverview(); })
              ),
              focusPauseBox.row
            )
          : null,
        state.bankPickerKid === child.username
          ? (() => {
              const bankReason = el("input", { type: "text", placeholder: "Reason (e.g. Chores, Reading, Lawn)", style: "flex:1;min-width:160px;" });
              const awardBank = (delta) => act("POST", `/api/kids/${uEnc}/bank/adjust`, { delta_mins: delta, reason: bankReason.value.trim() || null },
                `${delta > 0 ? "Awarded" : "Adjusted"} ${delta > 0 ? "+" : ""}${delta}m in ${child.display_name}'s Time Bank`);
              return el("div", { class: "sub-box" },
                el("div", { class: "kid-sub mb-8", style: "font-weight:500;" }, `Earned Time Bank · ${st.time_bank_mins || 0}m saved (child can redeem from their Omarchy bar):`),
                el("div", { class: "btn-row mb-8" }, bankReason),
                el("div", { class: "btn-row" },
                  ...GRANTS.map(([m, lbl]) => btn(`Award ${lbl}`, "ok sm", () => awardBank(m))),
                  st.time_bank_mins >= 15 ? btn("Redeem 15m Now", "hot sm", () => act("POST", `/api/kids/${uEnc}/bank/redeem`, { minutes: 15 }, `Redeemed 15m from ${child.display_name}'s bank`)) : null,
                  st.time_bank_mins >= 15 ? btn("-15m", "danger sm", () => awardBank(-15)) : null,
                  btn("Close", "sm ml-auto", () => { state.bankPickerKid = ""; renderOverview(); })
                )
              );
            })()
          : null
      ));
    }
    out.push(grid);
    mountKeepScroll(root, out);
  }

  function renderRequests() {
    const root = document.getElementById("tab-requests");
    const reqs = state.overview.pending_requests || [];
    const kids = state.overview.children || [];
    const pendingUsernames = new Set(reqs.map((r) => r.username));
    const cooldownEntries = kids
      .map((item) => {
        const st = item.status;
        const info = requestCooldownInfo(st.child.username, st.request_eligibility);
        return info ? { st, info } : null;
      })
      .filter((entry) => entry && (entry.info.isCooldown || !pendingUsernames.has(entry.st.child.username)))
      .sort((a, b) => a.st.child.display_name.localeCompare(b.st.child.display_name));

    const out = [];
    if (reqs.length === 0) {
      out.push(el("div", { class: "card" },
        makeEyebrow("Inbox", "All clear"),
        el("div", { class: "empty" }, "No pending screen-time or app unlock requests right now. New requests appear here instantly over SSE.")
      ));
    } else {
      out.push(makeEyebrow("Pending Approvals", `${reqs.length} waiting`), ...reqs.map((r) => renderRequestCard(r)));
    }

    if (cooldownEntries.length > 0) {
      out.push(el("div", { id: "sec-requests-cooldowns", class: "card" },
        makeEyebrow("Request Cooldowns", `${cooldownEntries.length} active`),
        el("div", { class: "kid-sub mb-8" }, "Approved requests pause new requests until 10 minutes before the granted time expires."),
        ...cooldownEntries.map(({ st, info }) => {
          const child = st.child;
          const uEnc = enc(child.username);
          return el("div", {
            class: "list-row clickable",
            onClick: () => navigate(`activity/${uEnc}`),
            title: `View ${child.display_name}'s activity`,
          },
            el("div", { style: "min-width:0;flex:1;" },
              el("div", { class: "audit-row-title" },
                el("span", null, child.display_name),
                el("span", { class: "audit-meta" }, `@${child.username} · ${info.grantLabel}`)
              ),
              el("div", { class: "kid-sub" }, info.detail)
            ),
            makePill("warn", info.pillText)
          );
        })
      ));
    }

    mountKeepScroll(root, out);
  }

  const dayNameForMask = (m) => DAY_BITS.find(([b]) => b === m)?.[1] || DAY_BITS.filter(([b]) => m & b).map(([, name]) => name.slice(0, 3)).join(", ");
  const fmtDayMask = (m) => m === 0b0011111 ? "Weekdays" : m === 0b1100000 ? "Weekends" : m === 0b1111111 ? "Every day" : dayNameForMask(m);
  // Selects the saved days, adding an option for days the menu doesn't list (e.g. Mon, Wed, Fri).
  const selectDays = (sel, mask) => {
    const value = String(mask || "");
    if (![...sel.options].some((o) => o.value === value)) sel.append(el("option", { value }, fmtDayMask(mask)));
    sel.value = value;
  };
  const fmtWin = (w) => w ? `${String(w.start).slice(0, 5)}–${String(w.end).slice(0, 5)}` : "";

  // --- Limits on games, apps and websites ---

  const siteKey = (domain) => `site:${domain}`.toLowerCase();
  const limitKeyOf = (r) => r.domain ? siteKey(r.domain) : appRuleTargetKey(r).toLowerCase();
  const limitRules = (kid, key) => [...(kid.app_rules || []), ...(kid.web_rules || [])].filter((r) => limitKeyOf(r) === key);

  // A limit without minutes of its own shares the child's Fun time.
  const inFunTime = (r) => r?.action === "limit" && !r.daily_limit_mins;
  const funRules = (kid) => [...(kid.app_rules || []), ...(kid.web_rules || [])].filter(inFunTime);
  const fmtLimit = (mins) => mins && mins % 60 === 0 ? `${mins / 60}h` : fmtSecs(mins * 60);

  /** What the Hub needs to save a rule like `r` again. */
  function ruleBody(r) {
    if (r.domain) {
      // Without paused_until a pause has no end, and is saved again without one.
      const pause_mins = r.paused_until ? Math.max(1, Math.ceil((new Date(r.paused_until).getTime() - Date.now()) / 60000)) : undefined;
      return { domain: r.domain, action: r.action, daily_limit_mins: r.action === "limit" && r.daily_limit_mins || undefined, pause_mins };
    }
    const { label, match_type, match_value, action, daily_limit_mins = null, allowed_day_mask = null, allowed_window: w } = r;
    return { label, match_type, match_value, action, daily_limit_mins, allowed_day_mask, allowed_window: w ? `${String(w.start).slice(0, 5)}-${String(w.end).slice(0, 5)}` : null };
  }

  function limitText(r) {
    if (inFunTime(r)) return "In Fun time";
    const when = [r.allowed_day_mask ? fmtDayMask(r.allowed_day_mask) : "", fmtWin(r.allowed_window)].filter(Boolean).join(", ");
    let what = when ? "Allowed" : "Always allowed";
    if (r.action === "block") what = "Blocked";
    else if (r.action === "limit") what = `${fmtLimit(r.daily_limit_mins)} a day`;
    else if (r.action === "pause") what = !r.paused_until ? "Paused" : new Date(r.paused_until).getTime() > Date.now() ? `Paused until ${fmtAuditTime(r.paused_until)}` : "Pause ended";
    return when ? `${what}, ${when}` : what;
  }

  /** Saves the new rules before removing the ones they replace, so a failure never leaves the app without a limit. */
  async function replaceLimits(username, key, bodies) {
    const old = limitRules(state.overview.children.find((k) => k.status.child.username === username), key);
    for (const body of bodies) await api("POST", `/api/kids/${enc(username)}/${body.domain ? "web-rules" : "apps"}`, body);
    for (const r of old) {
      // The Hub keeps one rule per website, so saving a website already replaced its old rule.
      if (!r.domain) await api("DELETE", `/api/apps/${enc(r.id)}`);
      else if (bodies.length === 0) await api("DELETE", `/api/web-rules/${enc(r.id)}`);
    }
  }

  /** Gives every target of `thing` the same rule for each child, or no rule when `rule` is null. */
  async function setLimit(kids, thing, rule) {
    if (state.savingLimit) return;
    state.savingLimit = true;
    const undo = [];
    let failed = "";
    try {
      for (const kid of kids) {
        for (const target of thing.targets) {
          const username = kid.status.child.username, key = limitKeyOf(target), old = limitRules(kid, key);
          undo.push([username, key, old.map(ruleBody)]);
          // Allowed days and hours stay as they were unless `rule` sets them.
          const when = rule?.action !== "block" && !inFunTime(rule) && old[0] ? { allowed_day_mask: old[0].allowed_day_mask, allowed_window: old[0].allowed_window } : {};
          await replaceLimits(username, key, rule ? [ruleBody({ label: old[0]?.label || thing.label, ...target, ...when, ...rule })] : []);
        }
      }
      Object.assign(state, { limitSearch: "", editingLimit: "", exactApp: null, showExactApp: false });
    } catch (err) { failed = err.message; }
    await refreshOverview();
    state.savingLimit = false;
    const who = kids.length > 1 ? "all kids" : kids[0].status.child.display_name;
    showToast(failed || (inFunTime(rule) ? `${thing.label} is in Fun time for ${who}` : rule ? `${thing.label}: ${limitText(rule)} for ${who}` : `Removed the limit on ${thing.label} for ${who}`), async () => {
      try { for (const u of undo) await replaceLimits(...u); showToast("Undone"); } catch (err) { showToast(err.message); }
      refreshOverview();
    });
  }

  /** Sets the weekday or weekend Fun time of every given child. */
  async function setFunTime(kids, day, mins) {
    const save = (kid, fun) => api("PUT", `/api/kids/${enc(kid.status.child.username)}/fun-time`, fun);
    const old = kids.map((kid) => kid.status.fun_time);
    state.editingLimit = "";
    try {
      for (const [i, kid] of kids.entries()) await save(kid, { ...old[i], [day]: mins });
    } catch (err) { showToast(err.message); return refreshOverview(); }
    await refreshOverview();
    showToast(`Fun time on ${day === "weekday_mins" ? "weekdays" : "weekends"}: ${fmtLimit(mins)} for ${kids.length > 1 ? "all kids" : kids[0].status.child.display_name}`, async () => {
      try { for (const [i, kid] of kids.entries()) await save(kid, old[i]); showToast("Undone"); } catch (err) { showToast(err.message); }
      refreshOverview();
    });
  }

  function renderFunTime(allKids) {
    const kids = allKids.filter((kid) => funRules(kid).length), solo = allKids.length === 1;
    if (!kids.length) return null;
    const things = new Map(kids.flatMap((kid) => funRules(kid).map((r) => [limitKeyOf(r), { label: r.label || r.domain, targets: [r.domain ? { domain: r.domain } : { match_type: r.match_type, match_value: r.match_value }] }])));
    const names = (list) => list.map((kid) => kid.status.child.display_name).join(", ");
    const now = solo ? (kids[0].status.active_app_limits || []).find((l) => l.members) : null;
    const amounts = (title, day) => {
      const mins = kids.map((kid) => kid.status.fun_time[day]), same = mins.every((m) => m === mins[0]);
      const choice = (label, on, onClick, extra) => btn(label, `chip${on ? " selected" : ""}`, onClick, { "aria-pressed": on, "aria-label": `${title}: ${label}`, ...extra });
      const other = same && ![30, 60, 90, 120].includes(mins[0]), editing = state.editingLimit === day;
      const input = el("input", { type: "number", min: "0", max: "1440", required: "true", value: same ? mins[0] : "", "aria-label": `${title}: minutes a day` });
      return el("div", { class: "fun-day" },
        el("div", { class: "row-title" }, title),
        el("div", { class: "btn-row gap-6" },
          ...[30, 60, 90, 120].map((m) => choice(fmtLimit(m), same && mins[0] === m, () => setFunTime(kids, day, m))),
          choice(other ? fmtLimit(mins[0]) : "Other…", other, () => { state.editingLimit = editing ? "" : day; renderRules(); }, { "aria-expanded": editing })),
        editing ? el("form", { class: "btn-row gap-6 fun-other", onSubmit: (e) => { e.preventDefault(); setFunTime(kids, day, Number(input.value)); } },
          input, el("span", { class: "kid-sub" }, "minutes a day"), submitBtn("Save", "hot sm")) : null,
        same ? null : el("div", { class: "kid-sub fun-other" }, kids.map((kid, i) => `${kid.status.child.display_name}: ${fmtLimit(mins[i])}`).join(" · ")));
    };
    const old = (state.overview.sync?.devices || []).filter((d) => semverNewer(state.overview.version, d.version)
      && kids.some((kid) => (d.local_users || []).some((u) => u.username === kid.status.child.username)));
    return el("div", { id: "funTime", class: "sub-box" },
      el("div", { class: "card-head" },
        el("div", null, el("div", { class: "kid-name" }, "Fun time"),
          el("div", { class: "kid-sub" }, solo ? "One daily limit shared by everything here" : `Each child gets their own time${kids.length < allKids.length ? `. Not used yet for ${names(allKids.filter((k) => !kids.includes(k)))}` : ""}`)),
        solo ? btn("+30m", "ok sm", () => grantApp(kids[0].status.child, "Fun time", FUN_TIME_KEY, 30), { title: "Allow everything in Fun time for 30 more minutes" }) : null),
      now ? el("div", { class: "progress-track" }, el("div", { class: `progress-fill${now.allowed_now ? "" : " danger"}`, style: `width:${now.daily_limit_secs ? Math.min(100, now.used_secs_today / now.daily_limit_secs * 100) : 100}%` })) : null,
      now ? el("div", { class: "kid-sub mb-12" }, now.allowed_now ? `${fmtSecs(now.used_secs_today - now.used_secs_today % 60)} used today, ${fmtSecs(now.remaining_secs)} left` : "Used up for today") : null,
      amounts("Weekdays", "weekday_mins"), amounts("Weekends", "weekend_mins"),
      el("div", { class: "btn-row gap-6 mt-12" }, ...[...things].map(([key, thing]) => {
        const who = kids.filter((kid) => funRules(kid).some((r) => limitKeyOf(r) === key));
        return btn(`${thing.label}${who.length < allKids.length ? ` (${names(who)})` : ""} ×`, "chip", () => setLimit(who, thing, null), { "aria-label": `Remove ${thing.label} from Fun time` });
      })),
      old.length ? el("div", { class: "hint" }, `${old.map((d) => d.device_name).join(", ")} ${old.length > 1 ? "run" : "runs"} an older Vesper. Until the update, each thing here may get the full time to itself there. `,
        el("button", { class: "inline-link", type: "button", onClick: () => setTab("settings") }, "Go to updates")) : null
    );
  }

  const LIMIT_CHOICES = [
    ["Fun time", "sm", { action: "limit", daily_limit_mins: null }],
    ["30m", "sm", { action: "limit", daily_limit_mins: 30 }], ["1h", "sm", { action: "limit", daily_limit_mins: 60 }],
    ["Block", "danger sm", { action: "block" }], ["Allow", "ok sm", { action: "allow" }],
  ];

  function limitButtons(kids, thing) {
    const has = (rule) => kids.every((kid) => thing.targets.every((t) => {
      const [r] = limitRules(kid, limitKeyOf(t));
      return r && r.action === rule.action && (r.daily_limit_mins ?? null) === (rule.daily_limit_mins ?? null);
    }));
    // A website without a rule is already allowed.
    return LIMIT_CHOICES.filter(([, , rule]) => rule.action !== "allow" || !thing.targets[0].domain).map(([label, cls, rule]) =>
      btn(label, `${cls}${has(rule) ? " selected" : ""}`, () => setLimit(kids, thing, rule), { "aria-pressed": has(rule), "aria-label": `${label}: ${thing.label}` }));
  }

  /** Everything the search can find: apps on the kids' devices, groups, well-known games and sites, and anything already limited. */
  function limitThings(kids) {
    const things = new Map();
    const add = (label, targets, category, sub) => {
      const key = targets.map(limitKeyOf).join(" ");
      if (!things.has(key)) things.set(key, { key, label, targets, category, sub });
      return things.get(key);
    };
    const noun = (category) => ({ games: "Game", chat: "Chat app", browsers: "Browser" })[category] || "App";
    for (const a of state.installedApps || []) {
      if (a.source === "webapp") continue; // It runs in the browser, so its website is what can be limited.
      const thing = add(a.label, [{ match_type: a.match_type, match_value: a.match_value }], a.category, noun(a.category));
      if (a.device_name) thing.sub += `${thing.sub.includes(" on ") ? "," : " on"} ${a.device_name}`;
    }
    for (const [value, label] of CATEGORY_LABELS) add(label, [{ match_type: "category", match_value: value }], null, `Every ${value === "terminals" ? "terminal" : noun(value).toLowerCase()}, now and later`);
    for (const g of SITE_GROUPS) add(g.label, g.domains.map((domain) => ({ domain })), null, g.domains.join(", "));
    for (const [label, domain] of KNOWN_SITES) add(label, [{ domain }], null, `Website, ${domain}`);
    for (const [label, match_type, match_value, category] of KNOWN_APPS) add(label, [{ match_type, match_value }], category, `${noun(category)}, not installed yet`);
    for (const kid of kids) {
      for (const r of kid.app_rules || []) add(r.label, [{ match_type: r.match_type, match_value: r.match_value }], null, "App");
      for (const r of kid.web_rules || []) add(r.domain, [{ domain: r.domain }], null, "Website");
    }
    return [...things.values()];
  }

  /** The limit each child has on `thing`, in words; "" when nobody has one. */
  function currentLimit(kids, thing) {
    const texts = kids.map((kid) => {
      const each = thing.targets.map((t) => limitRules(kid, limitKeyOf(t))[0]).map((r) => r ? limitText(r) : "");
      return each.every((t) => t === each[0]) ? each[0] : "Different for each site";
    });
    if (texts.every((t) => t === texts[0])) return texts[0];
    return kids.map((kid, i) => `${kid.status.child.display_name}: ${texts[i] || "No limit"}`).join(" · ");
  }

  function renderLimitResults(kids) {
    const list = document.getElementById("limitResults") || el("div", { id: "limitResults" });
    const q = state.limitSearch.trim().toLowerCase();
    const domain = q.replace(/^https?:\/\//, "").replace(/[/?#:].*$/, "").replace(/^www\./, "");
    const starts = (t) => t.label.toLowerCase().startsWith(q);
    const found = !q ? [] : limitThings(kids).filter((t) => `${t.label} ${t.sub} ${t.targets.map((x) => x.domain || x.match_value).join(" ")}`.toLowerCase().includes(q)
      || t.targets.length === 1 && t.targets[0].domain === domain).sort((a, b) => starts(b) - starts(a));
    if (/^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(domain) && !found.some((t) => t.targets.length === 1 && t.targets[0].domain === domain)) {
      found.push({ label: domain, targets: [{ domain }], sub: "Website" });
    }
    if (state.exactApp) found.unshift(state.exactApp);
    list.replaceChildren(...found.slice(0, 12).map((thing) => {
      const now = currentLimit(kids, thing);
      const group = !now && kids.length === 1 && thing.category ? limitRules(kids[0], `category:${thing.category}`)[0] : null;
      return el("div", { class: "list-row limit-row" },
        el("div", null,
          el("div", { class: "row-title" }, thing.label),
          el("div", { class: "kid-sub" }, [thing.sub, now ? `Now: ${now}` : "", group ? `Follows ${group.label}: ${limitText(group)}` : ""].filter(Boolean).join(" · "))
        ),
        el("div", { class: "btn-row gap-6" }, ...limitButtons(kids, thing))
      );
    }), ...(q && !found.length ? [el("div", { class: "hint" },
      state.loadingApps ? "Looking for apps on the kids' devices…" : `Nothing called “${state.limitSearch.trim()}” on the kids' devices. For a website, type its address, like example.com. `,
      state.loadingApps ? null : el("button", { class: "inline-link", type: "button", onClick: () => loadInstalledApps(true) }, "Look again")
    )] : []));
    return list;
  }

  /** The form under Change: any number of minutes, plus days and hours for an app or a pause for a website. */
  function renderLimitForm(kids, thing) {
    const rules = kids.map((kid) => limitRules(kid, thing.key)[0]), site = Boolean(thing.targets[0].domain);
    // The form starts empty for a blocked app and for children whose limits differ. Saving it empty changes nothing.
    const r = rules.every((x) => x && x.action !== "block" && limitText(x) === limitText(rules[0])) ? rules[0] : {};
    const mins = el("input", { type: "number", min: "1", max: "1440", value: r.daily_limit_mins || "", ...(site ? { required: "true" } : { placeholder: r.action ? "No limit" : "No change" }) });
    const days = el("select", null, el("option", { value: "" }, "Any day"), el("option", { value: String(0b0011111) }, "Weekdays only"), el("option", { value: String(0b1100000) }, "Weekends only"));
    selectDays(days, r.allowed_day_mask);
    const [start, end] = ["start", "end"].map((k) => el("input", { type: "time", value: String(r.allowed_window?.[k] || "").slice(0, 5) }));
    const pause = (label, pause_mins) => btn(label, "sm", () => setLimit(kids, thing, { action: "pause", paused_until: new Date(Date.now() + pause_mins * 60000).toISOString() }));
    return el("form", {
      class: "sub-box",
      onSubmit: (e) => {
        e.preventDefault();
        const limit = mins.value ? { action: "limit", daily_limit_mins: Number(mins.value) } : { action: "allow", daily_limit_mins: null };
        const when = { allowed_day_mask: Number(days.value) || null, allowed_window: start.value && end.value ? { start: start.value, end: end.value } : null };
        if (!r.action && !mins.value && !when.allowed_day_mask && !when.allowed_window) {
          state.editingLimit = "";
          renderRules();
          showToast(`${thing.label}: nothing changed`);
          return;
        }
        setLimit(kids, thing, site ? limit : { ...limit, ...when });
      },
    },
      el("div", { class: "btn-row gap-6 mb-12" }, ...limitButtons(kids, thing), ...(site ? [pause("Pause 1h", 60), pause("Pause 24h", 1440)] : [])),
      el("div", { class: "form-grid two" },
        field("Daily limit (minutes)", mins),
        site ? null : field("Allowed days", days),
        site ? null : el("div", { class: "field" }, el("span", null, "Allowed hours (optional)"), el("div", { class: "time-range" }, start, el("span", { class: "time-sep" }, "to"), end))
      ),
      el("div", { class: "btn-row mt-10" }, submitBtn("Save", "hot sm"))
    );
  }

  function renderLimitRow(kids, thing) {
    const editing = state.editingLimit === thing.key;
    const rule = limitRules(kids[0], thing.key)[0];
    const webApp = (state.installedApps || []).some((a) => a.source === "webapp" && limitKeyOf(a) === thing.key);
    const canGrant = kids.length === 1 && (rule.domain ? rule.daily_limit_mins : rule.action !== "allow" || rule.allowed_day_mask || rule.allowed_window);
    return el("div", { class: "list-row limit-row" },
      el("div", null, el("div", { class: "row-title" }, thing.label), el("div", { class: "kid-sub" }, currentLimit(kids, thing)),
        webApp ? el("div", { class: "kid-sub" }, "This opens in the browser, so the limit may not apply. Limit its website instead.") : null),
      el("div", { class: "btn-row gap-6" },
        canGrant ? btn("+30m", "ok sm", () => grantApp(kids[0].status.child, thing.label, appRuleTargetKey(rule), 30), { title: `Allow ${thing.label} for 30 more minutes` }) : null,
        btn(editing ? "Close" : "Change", "sm", () => { state.editingLimit = editing ? "" : thing.key; renderRules(); }, { "aria-expanded": editing }),
        btn("Remove", "sm", () => setLimit(kids, thing, null))
      ),
      editing ? renderLimitForm(kids, thing) : null
    );
  }

  function renderExactAppForm() {
    const label = el("input", { type: "text", placeholder: "e.g. Stardew Valley", required: "true" });
    const type = el("select", null, ...[
      ["binary", "Program name"], ["flatpak", "Flatpak App ID"], ["steam_app_id", "Steam AppID"], ["desktop_id", "Desktop ID"],
      ["android_package", "Android Package ID"], ["apple_bundle_id", "iPad / iOS Bundle ID"],
    ].map(([value, text]) => el("option", { value }, text)));
    const id = el("input", { type: "text", placeholder: "e.g. firefox, org.kde.krita or 413150", required: "true" });
    return el("form", {
      class: "sub-box",
      onSubmit: (e) => {
        e.preventDefault();
        state.exactApp = { label: label.value.trim(), targets: [{ match_type: type.value, match_value: id.value.trim() }], sub: id.value.trim() };
        state.showExactApp = false;
        renderRules();
      },
    },
      el("div", { class: "form-grid two" }, field("Name", label), field("Kind of ID", type), field("Exact ID", id)),
      el("div", { class: "btn-row mt-10" }, submitBtn("Choose a Limit", "hot sm"))
    );
  }

  function renderLimitsCard(kids) {
    const search = el("input", { id: "limitSearch", type: "text", value: state.limitSearch, spellcheck: "false", placeholder: "Type a name, like Minecraft or youtube.com", "aria-label": "Search games, apps and websites" });
    // The site groups appear in the search only; each of their sites has its own row here.
    const limited = limitThings(kids).filter((t) => t.targets.length === 1 && kids.some((k) => limitRules(k, t.key).some((r) => !inFunTime(r))))
      .map((t) => ({ ...t, label: kids.map((k) => limitRules(k, t.key)[0]).find(Boolean).label || t.targets[0].domain }));
    const fun = renderFunTime(kids);
    const list = el("div", { class: `mt-10${state.limitSearch.trim() ? " hidden" : ""}` },
      fun, fun && limited.length ? el("div", { class: "row-title mt-12" }, "Own limits") : null,
      ...limited.map((t) => renderLimitRow(kids, t)),
      fun || limited.length ? null : el("div", { class: "hint" }, "No limits yet. Choose Fun time on a few things and they share one daily limit."),
      state.showExactApp ? renderExactAppForm() : null,
      el("div", { class: "hint" }, "Firefox applies website limits after it restarts. On a shared computer they apply to everyone. ",
        el("button", { class: "inline-link", type: "button", onClick: () => { state.showExactApp = !state.showExactApp; renderRules(); } }, state.showExactApp ? "Cancel" : "Use an exact app ID"))
    );
    search.addEventListener("input", (e) => {
      e.stopPropagation(); // A search is not an unsaved edit.
      state.limitSearch = search.value;
      list.classList.toggle("hidden", Boolean(search.value.trim()));
      renderLimitResults(kids);
    });
    return el("div", { id: "sec-rules-apps", class: "card" }, makeEyebrow("01", "Games, Apps & Websites"), search, renderLimitResults(kids), list);
  }
  function renderRules() {
    const root = document.getElementById("tab-rules");
    const kids = state.overview.children || [];
    if (kids.length === 0) {
      mountKeepScroll(root, [el("div", { class: "card" }, el("div", { class: "kid-name" }, "No child accounts enrolled"),
        el("div", { class: "empty" }, "Enroll a child in Setup first to configure schedules, game limits, and DNS filtering."),
        btn("Go to Setup", "hot", () => setTab("settings")))]);
      return;
    }

    // The search keeps its place when a live update or the app list redraws the page.
    const mountRules = (nodes) => {
      const at = document.activeElement?.id === "limitSearch" ? document.activeElement.selectionStart : null;
      mountKeepScroll(root, nodes);
      if (at === null) return;
      const search = document.getElementById("limitSearch");
      search.focus({ preventScroll: true });
      search.setSelectionRange(at, at);
    };
    const current = kids.find((k) => k.status.child.username === state.selectedKid) || kids[0];
    state.selectedKid = current.status.child.username;
    const kidEnc = enc(state.selectedKid);
    const siblings = kids.filter((k) => k.status.child.username !== state.selectedKid);
    const pickKid = (username) => {
      state.rulesAllKids = !username;
      state.hoursDraft = null;
      if (username) state.selectedKid = username;
      state.editingFocusWinId = "";
      state.editingLimit = "";
      renderRules();
    };
    const allKids = state.rulesAllKids && kids.length > 1;
    const kidPill = (label, username, on) => btn(label, `chip${on ? " selected" : ""}`, () => pickKid(username), { "aria-pressed": on });
    const pillBar = el("div", { class: "kid-tabs" },
      ...kids.map((k) => kidPill(`${k.status.child.display_name} (@${k.status.child.username})`, k.status.child.username, !allKids && k === current)),
      kids.length > 1 ? kidPill("All kids", "", allKids) : null
    );
    if (allKids) {
      mountRules([el("div", { class: "rules-toolbar" }, pillBar), renderLimitsCard(kids),
        el("p", { class: "hint" }, "Choose one child to set bedtime, focus times and web filtering.")]);
      return;
    }

    const toolbar = el("div", { class: "rules-toolbar" },
      pillBar,
      siblings.length > 0
        ? btn(state.showCopyRules ? "Close Copy" : "Copy Rules to Siblings…", state.showCopyRules ? "sm" : "chip sm", () => {
            state.showCopyRules = !state.showCopyRules;
            renderRules();
          })
        : null
    );

    let copyCard = null;
    if (state.showCopyRules && siblings.length > 0) {
      const sibBoxes = siblings.map((s) => ({
        kid: s,
        box: makeCheckbox(true, `${s.status.child.display_name} (@${s.status.child.username})`),
      }));
      const cpSched = makeCheckbox(true, "Daily Schedule & Bedtime");
      const cpFocus = makeCheckbox(true, `Scheduled Focus Windows (${(current.focus_windows || []).length})`);
      const cpApps = makeCheckbox(true, `App & Game Rules (${(current.app_rules || []).length})`);
      const cpWeb = makeCheckbox(true, `Website Rules & DNS Policy (${(current.web_rules || []).length} rules)`);
      copyCard = el("form", {
        class: "card",
        onSubmit: (e) => {
          e.preventDefault();
          const targets = sibBoxes.filter((x) => x.box.input.checked).map((x) => x.kid);
          if (targets.length === 0) { showToast("Select at least one sibling"); return; }
          if (!cpSched.input.checked && !cpFocus.input.checked && !cpApps.input.checked && !cpWeb.input.checked) {
            showToast("Select at least one rule section to copy");
            return;
          }
          runSteps(async () => {
            for (const t of targets) {
              const tEnc = enc(t.status.child.username);
              if (cpSched.input.checked && (current.schedules || []).length > 0) {
                await api("PUT", `/api/kids/${tEnc}/schedule`, { schedules: current.schedules });
              }
              if (cpFocus.input.checked) {
                const existingFw = new Set((t.focus_windows || []).map((w) => `${w.label}|${w.day_mask}|${String(w.window?.start || "").slice(0, 5)}-${String(w.window?.end || "").slice(0, 5)}`));
                for (const fw of (current.focus_windows || [])) {
                  const winStr = `${String(fw.window?.start || "").slice(0, 5)}-${String(fw.window?.end || "").slice(0, 5)}`;
                  const sig = `${fw.label}|${fw.day_mask}|${winStr}`;
                  if (existingFw.has(sig)) continue;
                  await api("POST", `/api/kids/${tEnc}/focus-windows`, {
                    label: fw.label, day_mask: fw.day_mask, window: winStr, pause_budget: fw.pause_budget !== false,
                  });
                }
              }
              const copyLimits = async (rules) => {
                for (const r of rules) {
                  // A pause that has run out is not copied.
                  if (r.paused_until && new Date(r.paused_until).getTime() <= Date.now()) continue;
                  const key = limitKeyOf(r), body = ruleBody(r);
                  const same = limitRules(t, key).some((x) => JSON.stringify(ruleBody(x)) === JSON.stringify(body));
                  if (!same) await replaceLimits(t.status.child.username, key, [body]);
                }
              };
              if ([...(cpApps.input.checked ? current.app_rules || [] : []), ...(cpWeb.input.checked ? current.web_rules || [] : [])].some(inFunTime)) {
                await api("PUT", `/api/kids/${tEnc}/fun-time`, current.status.fun_time);
              }
              if (cpApps.input.checked) await copyLimits(current.app_rules || []);
              if (cpWeb.input.checked) {
                await copyLimits(current.web_rules || []);
                if (current.web_policy) {
                  await api("PUT", `/api/kids/${tEnc}/web-filter`, current.web_policy);
                }
              }
            }
            state.showCopyRules = false;
          }, `Copied rules from ${current.status.child.display_name} to ${targets.map((t) => t.status.child.display_name).join(", ")}`);
        },
      },
        el("div", { class: "card-head", style: "margin-bottom:8px;align-items:center;" },
          makeEyebrow("Bulk Apply", `Copy from ${current.status.child.display_name}`),
          el("div", { class: "btn-row gap-6" },
            btn("All", "sm", () => { sibBoxes.forEach((x) => { x.box.input.checked = true; }); state.unsaved = true; }),
            btn("None", "sm", () => { sibBoxes.forEach((x) => { x.box.input.checked = false; }); state.unsaved = true; })
          )
        ),
        el("div", { class: "kid-sub mb-10" }, `Apply ${current.status.child.display_name}'s selected policies to sibling profiles in one click (existing matching app/focus rules are kept without duplicating).`),
        el("div", { class: "form-grid two" },
          el("div", { class: "form-grid", style: "margin-top:0;" },
            el("div", { class: "caps", style: "color:var(--dim);" }, "Target Siblings"),
            ...sibBoxes.map((x) => x.box.row)
          ),
          el("div", { class: "form-grid", style: "margin-top:0;" },
            el("div", { class: "caps", style: "color:var(--dim);" }, "Sections to Copy"),
            cpSched.row, cpFocus.row, cpApps.row, cpWeb.row
          )
        ),
        el("div", { class: "btn-row mt-14" },
          submitBtn("Copy Selected Rules", "hot sm"),
          btn("Cancel", "sm", () => { state.showCopyRules = false; renderRules(); })
        )
      );
    }

    // 1. Daily Schedule & Bedtime
    // The form edits the weekday and weekend rows. Rows for any other days are listed as overrides and saved
    // unchanged. A day without a row has no limit.
    const FORM_MASKS = [0b0011111, 0b1100000, 0b1111111];
    const savedRow = (mask) => current.schedules.find((s) => s.day_mask === mask) || current.schedules.find((s) => s.day_mask === 0b1111111);
    const noLimit = { daily_limit_mins: null, allowed_windows: [] };
    const wd = savedRow(0b0011111) || noLimit;
    const we = savedRow(0b1100000) || noLimit;
    const dayOverrides = (current.schedules || []).filter((s) => !FORM_MASKS.includes(s.day_mask)).sort((a, b) => a.day_mask - b.day_mask);

    const wdMins = el("input", { type: "number", min: "0", max: "1440", value: wd.daily_limit_mins ?? "", placeholder: "Unlimited" });
    const weMins = el("input", { type: "number", min: "0", max: "1440", value: we.daily_limit_mins ?? "", placeholder: "Unlimited" });
    const hoursSaved = Boolean(wd.allowed_windows?.length || we.allowed_windows?.length);
    // When only one half has hours, the other stays blank (any time) instead of gaining hours on save.
    const hourInputs = (row, start, end) => [["start", start], ["end", end]].map(([k, fallback]) =>
      el("input", { type: "time", value: row.allowed_windows?.[0]?.[k].slice(0, 5) || (hoursSaved ? "" : fallback) }));
    const [wdStart, wdEnd] = hourInputs(wd, "07:00", "20:30");
    const [weStart, weEnd] = hourInputs(we, "07:30", "21:30");
    // The form edits the first window of the day; later ones are shown and kept until removed.
    const moreHours = (row) => {
      const more = { windows: row.allowed_windows?.slice(1) || [], node: null };
      more.clear = () => { more.windows = []; more.node?.remove(); };
      if (more.windows.length) {
        more.node = el("div", { class: "btn-row gap-6", style: "align-items:center;" },
          el("span", { class: "kid-sub", style: "margin:0;" }, `Also ${more.windows.map(fmtWin).join(", ")}`), btn("Remove", "sm", () => { more.clear(); keepHours(); }));
      }
      return more;
    };
    const wdMore = moreHours(wd), weMore = moreHours(we);
    const isSavedUnlimited = (wd.daily_limit_mins === null || wd.daily_limit_mins === undefined)
      && (we.daily_limit_mins === null || we.daily_limit_mins === undefined);
    const unlimitedDaytime = makeCheckbox(isSavedUnlimited, "Unlimited general daytime (no overall daily cap — bedtime, Focus, app & website rules still apply)");
    const limitHours = makeCheckbox(hoursSaved, "Enforce allowed hours / bedtime window");
    const wdBudgetWrap = field("Weekday daily budget (minutes, blank = unlimited)", wdMins);
    const weBudgetWrap = field("Weekend daily budget (minutes, blank = unlimited)", weMins);
    const wdHoursWrap = el("div", { class: "field" }, el("span", null, "Weekday allowed hours (blank = any time)"), el("div", { class: "time-range" }, wdStart, el("span", { class: "time-sep" }, "to"), wdEnd), wdMore.node);
    const weHoursWrap = el("div", { class: "field" }, el("span", null, "Weekend allowed hours (blank = any time)"), el("div", { class: "time-range" }, weStart, el("span", { class: "time-sep" }, "to"), weEnd), weMore.node);
    const syncScheduleUi = () => {
      const noCap = unlimitedDaytime.input.checked;
      wdBudgetWrap.classList.toggle("hidden", noCap);
      weBudgetWrap.classList.toggle("hidden", noCap);
      const enforce = limitHours.input.checked;
      wdHoursWrap.style.opacity = enforce ? "1" : "0.48";
      weHoursWrap.style.opacity = enforce ? "1" : "0.48";
    };
    unlimitedDaytime.input.addEventListener("change", () => {
      if (unlimitedDaytime.input.checked) {
        wdMins.value = "";
        weMins.value = "";
      } else if (wdMins.value.trim() === "" && weMins.value.trim() === "") {
        wdMins.value = "120";
        weMins.value = "180";
      }
      syncScheduleUi();
    });
    limitHours.input.addEventListener("change", syncScheduleUi);
    // Any other change on this page draws it again. Hours the parent hasn't saved yet stay as typed.
    const hourFields = [wdMins, weMins, wdStart, wdEnd, weStart, weEnd];
    const keepHours = () => {
      state.unsaved = true;
      state.hoursDraft = {
        kid: state.selectedKid, values: hourFields.map((i) => i.value), checks: [unlimitedDaytime.input.checked, limitHours.input.checked],
        cleared: [wdMore, weMore].map((more) => !more.windows.length),
      };
    };
    hourFields.forEach((input) => input.addEventListener("input", keepHours));
    [unlimitedDaytime, limitHours].forEach((box) => box.input.addEventListener("change", keepHours));
    const draft = state.hoursDraft?.kid === state.selectedKid ? state.hoursDraft : null;
    if (draft) {
      hourFields.forEach((input, i) => { input.value = draft.values[i]; });
      [unlimitedDaytime.input.checked, limitHours.input.checked] = draft.checks;
      [wdMore, weMore].forEach((more, i) => { if (draft.cleared[i]) more.clear(); });
    }
    syncScheduleUi();

    const formRow = (day_mask, mins, start, end, more) => ({
      day_mask,
      daily_limit_mins: unlimitedDaytime.input.checked || mins.value.trim() === "" ? null : Number(mins.value),
      allowed_windows: !limitHours.input.checked ? [] : [
        ...(start.value && end.value && start.value !== end.value ? [{ start: `${start.value}:00`, end: `${end.value}:00` }] : []),
        ...more.windows,
      ],
    });
    const schedulesWith = (overrides) => {
      const form = [formRow(0b0011111, wdMins, wdStart, wdEnd, wdMore), formRow(0b1100000, weMins, weStart, weEnd, weMore)];
      // An unlimited row the parent never saved could outrank an override that covers more days.
      const rows = [...form.filter((r) => savedRow(r.day_mask) || r.daily_limit_mins !== null || r.allowed_windows.length), ...overrides];
      return { schedules: rows.length ? rows : form };
    };
    const saveSchedule = (overrides, toastMsg) => act("PUT", `/api/kids/${kidEnc}/schedule`, schedulesWith(overrides), toastMsg, { onSuccess: () => { state.hoursDraft = null; } });

    const hasGamesRule = (current.app_rules || []).some((r) => r.match_type === "category" && String(r.match_value || "").toLowerCase() === "games");
    const hasChatRule = (current.app_rules || []).some((r) => r.match_type === "category" && String(r.match_value || "").toLowerCase() === "chat");
    const socialDomains = SITE_GROUPS[0].domains;
    const existingWebSet = new Set((current.web_rules || []).map((r) => String(r.domain || "").toLowerCase()));
    const missingSocialDomains = socialDomains.filter((d) => !existingWebSet.has(d));
    const applyNoGamesOrSocial = () => runSteps(async () => {
      if (!hasGamesRule) await api("POST", `/api/kids/${kidEnc}/apps`, { label: "All Games", match_type: "category", match_value: "games", action: "block", daily_limit_mins: null });
      if (!hasChatRule) await api("POST", `/api/kids/${kidEnc}/apps`, { label: "Chat & Social Apps", match_type: "category", match_value: "chat", action: "block", daily_limit_mins: null });
      for (const domain of missingSocialDomains) await api("POST", `/api/kids/${kidEnc}/web-rules`, { domain, action: "block" });
    }, `Blocked games & social media for ${current.status.child.display_name}`);

    const ovDaySel = el("select", null, ...DAY_BITS.map(([b, lbl]) => el("option", { value: String(b) }, lbl)));
    ovDaySel.value = String(1 << 4); // Default Friday (most common late-bedtime override)
    const ovMins = el("input", { type: "number", min: "0", max: "1440", value: isSavedUnlimited ? "" : "180", placeholder: "Unlimited" });
    const ovStart = el("input", { type: "time", value: "07:00" });
    const ovEnd = el("input", { type: "time", value: "22:30" });
    const saveDayOverride = () => {
      const mask = Number(ovDaySel.value);
      const nextOv = {
        day_mask: mask,
        daily_limit_mins: ovMins.value.trim() === "" ? null : Number(ovMins.value),
        allowed_windows: (ovStart.value && ovEnd.value && ovStart.value !== ovEnd.value)
          ? [{ start: `${ovStart.value}:00`, end: `${ovEnd.value}:00` }]
          : [],
      };
      const mergedOverrides = [...dayOverrides.filter((o) => o.day_mask !== mask), nextOv].sort((a, b) => a.day_mask - b.day_mask);
      saveSchedule(mergedOverrides,
        `Saved ${dayNameForMask(mask)} override for ${current.status.child.display_name}`);
    };

    // Shown and hidden in place, so opening it keeps unsaved edits in the schedule above.
    const toggleOverride = () => {
      const closed = overrideForm.classList.toggle("hidden");
      overrideBtn.textContent = closed ? "+ Add Day Override" : "Close Override";
    };
    const overrideBtn = btn("+ Add Day Override", "sm", toggleOverride);
    const overrideForm = el("div", { class: "sub-box hidden" },
      el("div", { class: "kid-sub mb-8", style: "font-weight:500;" }, "Add a single-day override (e.g. Friday late bedtime or mid-week sports):"),
      el("div", { class: "form-grid two" },
        field("Day of week", ovDaySel),
        field("Daily budget (minutes, blank = unlimited)", ovMins),
        el("div", { class: "field" }, el("span", null, "Allowed hours (blank = anytime)"), el("div", { class: "time-range" }, ovStart, el("span", { class: "time-sep" }, "to"), ovEnd))
      ),
      el("div", { class: "btn-row mt-10" },
        btn("Save Day Override", "hot sm", saveDayOverride),
        btn("Cancel", "sm", toggleOverride)
      )
    );

    // Saved on its own, so it is never part of a preset, a copied schedule or an unsaved form.
    const kidName = current.status.child.display_name;
    const logout = makeCheckbox(current.status.bedtime_logout, `Log ${kidName} out at bedtime`);
    logout.row.classList.add("switch");
    logout.input.setAttribute("role", "switch");
    logout.input.setAttribute("aria-describedby", "bedtimeLogoutHint");
    logout.input.addEventListener("input", (e) => e.stopPropagation());
    logout.input.addEventListener("change", async () => {
      const enabled = logout.input.checked;
      const saved = await act("PUT", `/api/kids/${kidEnc}/bedtime-logout`, { enabled }, enabled ? `${kidName} will be logged out at bedtime` : `${kidName}'s screen will lock at bedtime`);
      if (!saved) logout.input.checked = !enabled;
    });
    const tooOld = (state.overview.sync?.devices || []).filter((d) => (d.platform || "linux") === "linux" && !semverNewer(d.version, "0.18.6")
      && (d.local_users || []).some((u) => u.username === current.status.child.username));
    const logoutBox = el("div", { id: "bedtimeLogout", class: "sub-box" },
      logout.row,
      el("div", { id: "bedtimeLogoutHint" },
        el("div", { class: "hint", style: "color:var(--warn);" }, "Unsaved work is lost."),
        el("div", { class: "hint" }, `Works on Linux computers. Tablets lock as before. ${kidName}'s 5-minute warning says to save.`),
        el("div", { class: "hint" }, `If ${kidName} signs in again that night, the screen locks.`)),
      hoursSaved ? null : el("div", { class: "hint" }, `${kidName} has no bedtime yet, so this does nothing until you set one.`),
      tooOld.length ? el("div", { class: "hint" }, `${tooOld.map((d) => d.device_name).join(", ")} ${tooOld.length > 1 ? "need" : "needs"} a Vesper update first. Until then the screen only locks there. `,
        el("button", { class: "inline-link", type: "button", onClick: () => setTab("settings") }, "Go to updates")) : null);

    // The login check is only offered on systems where real sign-ins were tested.
    const computers = (state.overview.sync?.devices || []).filter((d) => (d.platform || "linux") === "linux").flatMap((d) => {
      const account = (d.local_users || []).find((u) => u.username === current.status.child.username);
      return account ? [{ name: d.device_name, gate: d.login_gate, admin: account.admin }] : [];
    });
    if (current.status.child.uid < 1000000) computers.push({ name: "The Hub computer", gate: state.overview.setup?.pam?.gate, admin: current.hub_admin });
    const works = (c) => !c.admin && (c.gate === "off" || c.gate === "on");
    const names = (list) => list.map((c) => c.name).join(", ");
    const noLoginOn = current.status.bedtime_no_login;
    const noLogin = makeCheckbox(noLoginOn, `Stop ${kidName} signing in at bedtime`);
    noLogin.row.classList.add("switch");
    noLogin.input.setAttribute("role", "switch");
    noLogin.input.setAttribute("aria-describedby", "bedtimeNoLoginHint");
    noLogin.input.addEventListener("input", (e) => e.stopPropagation());
    noLogin.input.addEventListener("change", async () => {
      const enabled = noLogin.input.checked;
      const saved = await act("PUT", `/api/kids/${kidEnc}/bedtime-no-login`, { enabled }, enabled ? `${kidName} can't sign in at bedtime` : `${kidName} can sign in at any time`);
      if (!saved) noLogin.input.checked = !enabled;
    });
    const noLoginNote = (list, text) => list.length ? el("div", { class: "hint" }, `${names(list)}: ${text}`) : null;
    const noLoginBox = el("div", { id: "bedtimeNoLogin", class: "sub-box" },
      computers.some(works) || noLoginOn ? noLogin.row : el("div", { class: "row-title" }, `Stopping ${kidName} from signing in at bedtime isn't available yet`),
      el("div", { id: "bedtimeNoLoginHint" },
        el("div", { class: "hint" }, "Parents and administrators can always sign in. If Vesper stops working, everyone can within about a minute."),
        el("div", { class: "hint" }, `If a computer signs ${kidName} in automatically, as Omarchy does when it starts, Vesper locks the screen instead.`),
        el("div", { class: "hint" }, `On GNOME, ${kidName} can still unlock a screen that was already locked. Vesper soon locks it again.`),
        el("div", { class: "hint" }, "Works on Linux computers. Tablets lock as before."),
        noLoginNote(computers.filter((c) => !c.gate), "needs a Vesper update first. Until then only the screen locks."),
        noLoginNote(computers.filter((c) => c.gate && c.admin), `${kidName} is an administrator there, so sign-ins are never stopped.`),
        noLoginNote(computers.filter((c) => c.gate === "untested" && !c.admin), "stays off, because sign-ins weren't tested on its system."),
        noLoginOn ? noLoginNote(computers.filter((c) => works(c) && c.gate === "off"), "not on yet. It takes about a minute while the computer is online.") : null));

    const schedForm = el("form", {
      id: "sec-rules-schedule",
      class: "card",
      onSubmit: (e) => {
        e.preventDefault();
        saveSchedule(dayOverrides, `Schedule saved for ${current.status.child.display_name}`);
      },
    },
      makeEyebrow("02", "Daily Schedule & Bedtime"),
      el("div", { class: "btn-row mb-12" }, ...SCHEDULE_PRESETS.map((p) => btn(p.label, "chip", () => {
        wdMins.value = p.wd === null ? "" : String(p.wd); weMins.value = p.we === null ? "" : String(p.we);
        wdStart.value = p.wdStart; wdEnd.value = p.wdEnd; weStart.value = p.weStart; weEnd.value = p.weEnd;
        wdMore.clear(); weMore.clear();
        unlimitedDaytime.input.checked = p.wd === null && p.we === null;
        limitHours.input.checked = p.enforceHours !== false;
        keepHours();
        syncScheduleUi();
        showToast(`Preset "${p.label}" loaded — click Save Schedule`);
      }))),
      el("div", { class: "mb-8" }, unlimitedDaytime.row),
      el("div", { class: "form-grid two" },
        wdBudgetWrap,
        weBudgetWrap,
        wdHoursWrap,
        weHoursWrap
      ),
      el("div", { class: "mt-12" }, limitHours.row),
      logoutBox,
      noLoginBox,
      [wd, we].some((row) => row !== noLimit && (row.daily_limit_mins === null || row.daily_limit_mins === undefined))
        ? el("div", { class: "sub-box" },
            el("div", { class: "list-row", style: "padding:0;border:0;flex-wrap:wrap;gap:8px;" },
              el("div", { style: "min-width:0;flex:1;" },
                el("div", { class: "row-title" }, "Open daytime active — specific rules still apply"),
                el("div", { class: "kid-sub" }, `${wd.allowed_windows?.[0] ? `Bedtime ${String(wd.allowed_windows[0].end).slice(0, 5)} weekdays` : "No bedtime window"} · ${(current.focus_windows || []).length} Focus window${(current.focus_windows || []).length === 1 ? "" : "s"} · ${(current.app_rules || []).length} app rule${(current.app_rules || []).length === 1 ? "" : "s"} · ${(current.web_rules || []).length} website rule${(current.web_rules || []).length === 1 ? "" : "s"}`)
              ),
              (!hasGamesRule || !hasChatRule || missingSocialDomains.length > 0)
                ? btn("+ Block Games & Social Media", "hot sm", applyNoGamesOrSocial, { title: "Block All Games, Chat & Social Apps, and major social media websites without removing existing rules" })
                : makePill("ok", "Games & Social Guarded")
            )
          )
        : null,
      dayOverrides.length > 0 ? el("div", { class: "divider" },
        el("div", { class: "caps mb-8", style: "color:var(--dim);" }, `Per-Day Overrides (${dayOverrides.length})`),
        ...dayOverrides.map((ov) => el("div", { class: "list-row" },
          el("div", null,
            el("div", { class: "row-title" }, dayNameForMask(ov.day_mask)),
            el("div", { class: "kid-sub mono" }, `${ov.daily_limit_mins !== null && ov.daily_limit_mins !== undefined ? fmtSecs(ov.daily_limit_mins * 60) : "Unlimited"}${ov.allowed_windows?.length ? ` · ${ov.allowed_windows.map(fmtWin).join(", ")}` : " · anytime"}`)
          ),
          btn("Remove", "danger sm", () => {
            const remaining = dayOverrides.filter((o) => o.day_mask !== ov.day_mask);
            saveSchedule(remaining,
              `Removed ${dayNameForMask(ov.day_mask)} override`);
          })
        ))
      ) : null,
      overrideForm,
      el("div", { class: "btn-row mt-14" },
        submitBtn("Save Schedule", "hot"),
        overrideBtn
      )
    );

    // 2. Scheduled Focus Windows
    const focusForm = (fw) => {
      const label = el("input", { type: "text", placeholder: "e.g. Homework Focus", value: fw ? fw.label : "Homework", required: "true" });
      const days = el("select", null, ...[[0b0011111, "Weekdays (Mon–Fri)"], [0b1100000, "Weekends (Sat–Sun)"], [0b1111111, "Every Day"]].map(([v, text]) => el("option", { value: String(v) }, text)));
      selectDays(days, fw?.day_mask || 0b0011111);
      const start = el("input", { type: "time", value: String(fw?.window?.start || "15:30").slice(0, 5), required: "true" });
      const end = el("input", { type: "time", value: String(fw?.window?.end || "17:00").slice(0, 5), required: "true" });
      const pause = makeCheckbox(fw?.pause_budget !== false, "Pause daily play-budget burn during this window");
      return el("form", {
        class: fw ? "sub-box" : "divider",
        onSubmit: (e) => {
          e.preventDefault();
          const name = label.value.trim();
          runSteps(async () => {
            await api("POST", `/api/kids/${kidEnc}/focus-windows`, { label: name, day_mask: Number(days.value), window: `${start.value}-${end.value}`, pause_budget: pause.input.checked });
            if (fw) await api("DELETE", `/api/focus-windows/${enc(fw.id)}`);
            state[fw ? "editingFocusWinId" : "showAddFocusWin"] = "";
          }, `${fw ? "Updated" : "Added"} Focus window "${name}"`);
        },
      },
        el("div", { class: "form-grid two" },
          field("Window label", label),
          field("Days", days),
          el("div", { class: "field" }, el("span", null, "Focus hours"), el("div", { class: "time-range" }, start, el("span", { class: "time-sep" }, "to"), end))
        ),
        el("div", { class: "mt-10" }, pause.row),
        el("div", { class: "btn-row mt-10" },
          submitBtn(fw ? "Save Changes" : "Add Focus Window", "hot sm"),
          fw ? btn("Cancel", "sm", () => { state.editingFocusWinId = ""; renderRules(); }) : null
        )
      );
    };
    const focusWinCard = el("div", { id: "sec-rules-focus", class: "card" },
      el("div", { class: "card-head", style: "margin-bottom:8px;align-items:center;" },
        makeEyebrow("03", "Scheduled Focus Windows"),
        btn(state.showAddFocusWin ? "Close" : "+ Add Window", state.showAddFocusWin ? "sm" : "chip sm", () => {
          state.showAddFocusWin = !state.showAddFocusWin;
          renderRules();
        })
      ),
      ...((current.focus_windows || []).length === 0
        ? [el("div", { class: "kid-sub" }, "No scheduled Focus windows. Click + Add Window to automatically block games & chat during homework hours.")]
        : current.focus_windows.map((fw) => {
            if (state.editingFocusWinId === fw.id) return focusForm(fw);
            return el("div", { class: "list-row" },
              el("div", null,
                el("div", { class: "row-title" }, fw.label),
                el("div", { class: "kid-sub mono" }, `${fmtDayMask(fw.day_mask)} · ${fmtWin(fw.window)}${fw.pause_budget ? " · pauses budget" : ""}`)
              ),
              el("div", { class: "btn-row gap-6" },
                btn("Edit", "sm", () => { state.editingFocusWinId = fw.id; renderRules(); }),
                btn("Remove", "danger sm", () => act("DELETE", `/api/focus-windows/${enc(fw.id)}`, undefined, `Removed Focus window "${fw.label}"`))
              )
            );
          })),
      state.showAddFocusWin ? focusForm() : null
    );

    // 4. DNS & browser safety
    const wp = current.web_policy || { enabled: false, dns_server: "", block_doh_dot: true, apply_browser_policies: false, force_safe_search: true, disable_incognito: true, blocked_domains: [], allowed_domains: [] };

    const initialDns = (wp.enabled && wp.dns_server) ? wp.dns_server.trim() : "";
    const initialDnsHost = (wp.dns_hostname || "").trim();
    let dnsMode = (!initialDns && !initialDnsHost)
      ? "network"
      : (DNS_PROVIDERS.find((p) => (p.ip && p.ip === initialDns) || (p.host && p.host === initialDnsHost))?.id || "custom");
    const wfDns = el("input", { type: "text", value: initialDns, placeholder: "e.g. 1.1.1.3 or local AdGuard IP" });
    const wfDnsHost = el("input", { type: "text", value: initialDnsHost, placeholder: "e.g. family.cloudflare-dns.com (Android / iPad Private DNS)" });
    const wfDnsWrap = field("Filtered DNS server IP (Linux)", wfDns);
    const wfDnsHostWrap = field("Private DNS / DoT hostname (Tablets & Mobile, optional)", wfDnsHost);
    const wfDoh = makeCheckbox(Boolean(wp.enabled && wp.block_doh_dot !== false), "Block encrypted DNS bypass (DoT port 853 & browser DoH — keeps kids on your DNS)");
    const wfBrowser = makeCheckbox(wp.apply_browser_policies === true, "Apply Chromium / Brave / Vivaldi / Firefox browser safety (SafeSearch & No Incognito — applies system-wide on shared PCs)");
    const wfSafe = makeCheckbox(wp.force_safe_search !== false, "Force SafeSearch & YouTube Restricted Mode");
    const wfIncog = makeCheckbox(wp.disable_incognito !== false, "Disable Incognito / Private windows");
    const wfBrowserSub = el("div", { class: `form-grid${wp.apply_browser_policies === true ? "" : " hidden"}`, style: "margin-top:0;padding-left:26px;" }, wfSafe.row, wfIncog.row);
    wfBrowser.input.addEventListener("change", () => { wfBrowserSub.classList.toggle("hidden", !wfBrowser.input.checked); });
    const legacyBlocked = (wp.blocked_domains || []).filter(Boolean);

    const providerGrid = el("div", { class: "provider-grid" });
    const syncDnsUi = () => {
      wfDnsWrap.classList.toggle("hidden", dnsMode === "network");
      wfDnsHostWrap.classList.toggle("hidden", dnsMode === "network");
      clear(providerGrid);
      for (const p of DNS_PROVIDERS) {
        const isSel = dnsMode === p.id;
        providerGrid.appendChild(el("button", {
          class: `provider-btn${isSel ? " selected" : ""}`, type: "button",
          onClick: () => {
            dnsMode = p.id;
            state.unsaved = true;
            if (p.id === "network") {
              wfDns.value = "";
              wfDnsHost.value = "";
            } else if (p.ip) {
              wfDns.value = p.ip;
              wfDnsHost.value = p.host || "";
            } else {
              wfDns.focus();
            }
            syncDnsUi();
          },
        }, el("div", { class: "provider-title" }, p.label), el("div", { class: "provider-sub" }, p.sub)));
      }
    };
    syncDnsUi();
    wfDns.addEventListener("input", () => {
      const val = wfDns.value.trim();
      const hostVal = wfDnsHost.value.trim();
      dnsMode = (!val && !hostVal) ? "network" : (DNS_PROVIDERS.find((p) => p.ip && p.ip === val)?.id || "custom");
      syncDnsUi();
    });

    const migrateLegacyDomains = () => runSteps(async () => {
      for (const domain of legacyBlocked) await api("POST", `/api/kids/${kidEnc}/web-rules`, { domain, action: "block" });
      await api("PUT", `/api/kids/${kidEnc}/web-filter`, { ...wp, dns_server: wp.dns_server || null, dns_hostname: wp.dns_hostname || null, disable_devtools: false, blocked_domains: [] });
    }, `Moved ${legacyBlocked.length} domain${legacyBlocked.length === 1 ? "" : "s"} to Limits`);

    const dnsForm = el("form", {
      onSubmit: (e) => {
        e.preventDefault();
        const dnsVal = dnsMode === "network" ? null : (wfDns.value.trim() || null);
        const dnsHostVal = dnsMode === "network" ? null : (wfDnsHost.value.trim() || null);
        const doh = wfDoh.input.checked;
        const enabled = Boolean(dnsVal || dnsHostVal || doh);
        act("PUT", `/api/kids/${kidEnc}/web-filter`, {
          enabled, dns_server: dnsVal, dns_hostname: dnsHostVal, block_doh_dot: doh,
          apply_browser_policies: wfBrowser.input.checked, force_safe_search: wfSafe.input.checked,
          disable_incognito: wfIncog.input.checked, disable_devtools: false,
          blocked_domains: legacyBlocked, allowed_domains: wp.allowed_domains || [],
        }, dnsVal ? `DNS set to ${dnsVal}${dnsHostVal ? ` (${dnsHostVal})` : ""}` : (dnsHostVal ? `Private DNS set to ${dnsHostVal}` : (doh ? "Using Router / Network DNS (DoT/DoH bypass blocked)" : "Using Router / Network DNS (unchanged)")));
      },
    },
      el("div", { class: "kid-sub mb-12" }, "Keep your router's existing DNS (UniFi UDM, Pi-hole, AdGuard) or override per-child via isolated nftables (Linux) and Private DNS (Android / iPad)."),
      el("div", { class: "form-grid" },
        providerGrid, wfDnsWrap, wfDnsHostWrap, wfDoh.row, wfBrowser.row, wfBrowserSub,
        legacyBlocked.length > 0 ? el("div", { class: "sub-box" },
          el("div", { class: "list-row", style: "padding:0;border:0;flex-wrap:wrap;gap:8px;" },
            el("div", null,
              el("div", { class: "row-title" }, `Legacy blocked domains (${legacyBlocked.length})`),
              el("div", { class: "kid-sub mono" }, legacyBlocked.join(", "))
            ),
            btn("Move to Limits", "ok sm", migrateLegacyDomains)
          )
        ) : null
      ),
      el("div", { class: "btn-row mt-14" }, submitBtn("Save Web & DNS Settings", "hot"))
    );

    const webCard = el("div", { id: "sec-rules-web", class: "card" },
      makeEyebrow("04", "DNS & Browser Safety"),
      dnsForm
    );

    mountRules([toolbar, copyCard, renderLimitsCard([current]), schedForm, focusWinCard, webCard]);
    state.unsaved = Boolean(draft);
  }

  function selectActivityKid(username) {
    const clean = username || "";
    state.activityKid = clean;
    state.expandedWebDomain = "";
    state.activityAppsVisible = 15;
    state.auditVisibleCount = 20;
    const nextHash = clean ? `#activity/${enc(clean)}` : "#activity";
    if (window.location.hash !== nextHash) {
      try { history.pushState(null, "", nextHash); } catch (_) { window.location.hash = nextHash; }
    }
    loadActivityReports();
    renderActivity();
  }

  function renderActivity() {
    const root = document.getElementById("tab-activity");
    const kids = state.overview.children || [];
    if (kids.length === 0) {
      mountKeepScroll(root, [el("div", { class: "card" }, el("div", { class: "empty" }, "Enroll a child in Setup to view 7-day activity reports."))]);
      return;
    }

    const isAllKids = kids.length > 1 && !state.activityKid;
    const activeKidUsername = isAllKids ? "" : (state.activityKid || kids[0].status.child.username);
    const activeKidOverview = activeKidUsername ? kids.find((k) => k.status.child.username === activeKidUsername) : null;
    const activeKidName = activeKidOverview ? activeKidOverview.status.child.display_name : activeKidUsername;
    const targetKids = isAllKids ? kids : (activeKidOverview ? [activeKidOverview] : []);

    const pillBar = el("div", { class: "kid-tabs", role: "group", "aria-label": "Filter activity by child" },
      kids.length > 1
        ? btn(`All (${kids.length})`, `chip${isAllKids ? " selected" : ""}`, () => selectActivityKid(""), {
            "data-kid": "all",
            "aria-pressed": isAllKids ? "true" : "false",
          })
        : null,
      ...kids.map((k) => {
        const u = k.status.child.username;
        const selected = !isAllKids && u === activeKidUsername;
        return btn(`${k.status.child.display_name} (@${u})`, `chip${selected ? " selected" : ""}`, () => selectActivityKid(u), {
          "data-kid": u,
          "aria-pressed": selected ? "true" : "false",
        });
      })
    );

    const makeKidTag = (username, displayName) => el("button", {
      type: "button",
      class: "kid-tag clickable",
      title: `Filter Activity to ${displayName}`,
      onClick: (e) => {
        e.stopPropagation();
        selectActivityKid(username);
      },
    }, displayName);

    const reportsLoaded = targetKids.length > 0 && targetKids.every((k) => Boolean(state.reportCache[k.status.child.username]));
    const todayIso = new Date().toLocaleDateString("en-CA");
    const dayNames = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const formatDayCol = (iso) => {
      const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(String(iso || ""));
      if (!m) return { short: String(iso || "").slice(5), sub: "", full: String(iso || ""), isToday: false };
      const dt = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
      const isToday = iso === todayIso;
      const wk = dayNames[dt.getDay()] || "";
      return {
        short: isToday ? "Today" : wk,
        sub: `${m[2]}/${m[3]}`,
        full: `${wk} ${m[2]}/${m[3]}`,
        isToday,
      };
    };

    const csvHref = isAllKids
      ? "/api/activity/report.csv?days=7"
      : `/api/kids/${enc(activeKidUsername)}/report.csv?days=7`;
    const csvDownload = isAllKids
      ? "vesper-all-kids-7d.csv"
      : `vesper-${activeKidUsername}-7d.csv`;

    const chartCard = el("div", { class: "card" },
      el("div", { class: "card-head" },
        makeEyebrow("Screen Time", isAllKids ? "All Kids · Last 7 Days" : `${activeKidName} · Last 7 Days`),
        el("a", { class: "btn sm", href: csvHref, download: csvDownload }, "Export CSV")
      )
    );

    let appsCard = null;

    if (!reportsLoaded) {
      chartCard.appendChild(el("div", { class: "empty" }, "Loading activity report..."));
    } else {
      let days = [];
      let totalSecs = 0;
      let kidTotals = [];

      if (isAllKids) {
        const dayMap = new Map();
        for (const k of targetKids) {
          const u = k.status.child.username;
          const dn = k.status.child.display_name;
          const rep = state.reportCache[u]?.report;
          const kDays = rep?.days || [];
          let kTotal = Number(rep?.total_active_secs || 0);
          let kToday = Number(k.status.access?.active_secs_today || 0);
          for (const d of kDays) {
            const secs = Number(d.active_secs || 0);
            let agg = dayMap.get(d.date);
            if (!agg) {
              agg = { date: d.date, active_secs: 0, byKid: [] };
              dayMap.set(d.date, agg);
            }
            agg.active_secs += secs;
            if (secs > 0) agg.byKid.push({ username: u, displayName: dn, active_secs: secs });
            if (d.date === todayIso) kToday = secs;
          }
          if (!rep?.total_active_secs && kDays.length > 0) {
            kTotal = kDays.reduce((acc, d) => acc + Number(d.active_secs || 0), 0);
          }
          totalSecs += kTotal;
          kidTotals.push({ username: u, displayName: dn, totalSecs: kTotal, todaySecs: kToday });
        }
        days = Array.from(dayMap.values()).sort((a, b) => a.date.localeCompare(b.date));
        kidTotals.sort((a, b) => (b.totalSecs - a.totalSecs) || a.displayName.localeCompare(b.displayName));
      } else {
        const repData = state.reportCache[activeKidUsername];
        days = (repData?.report?.days || []).map((d) => ({ ...d, byKid: null }));
        totalSecs = Number(repData?.report?.total_active_secs || 0);
        // Same choice as the Hub: the row covering the fewest days wins, and "No School Today" uses Saturday's.
        const schedules = activeKidOverview?.schedules || [];
        for (const d of days) {
          const isHoliday = d.date === todayIso && activeKidOverview?.status.holiday_today;
          const bit = 1 << (isHoliday ? 5 : (new Date(`${d.date}T12:00:00`).getDay() + 6) % 7);
          const dayCount = (s) => DAY_BITS.filter(([b]) => s.day_mask & b).length;
          const row = schedules.filter((s) => s.day_mask & bit).sort((a, b) => dayCount(a) - dayCount(b))[0];
          d.budgetSecs = row?.daily_limit_mins == null ? null : row.daily_limit_mins * 60;
        }
        if (schedules.length > 0 && days.every((d) => d.budgetSecs === null)) {
          chartCard.appendChild(el("div", { class: "kid-sub mb-8" }, "Open daytime schedule — no overall daily cap (bedtime, Focus, app & website limits still apply)."));
        }
      }

      const avgSecs = days.length > 0 ? Math.round(totalSecs / days.length) : 0;
      const todayEntry = days.find((d) => d.date === todayIso) || days.at(-1);
      const todayTotalSecs = Number(todayEntry?.active_secs || 0);

      const stat = (label, secs, cls = "stat-value") => el("div", { class: "stat" }, el("div", { class: "stat-label" }, label), el("div", { class: cls }, fmtSecs(secs)));
      chartCard.appendChild(el("div", { class: isAllKids ? "stats-row" : "stats-row two" },
        stat("7-Day Total", totalSecs, "stat-value grad"),
        stat("Daily Avg", avgSecs),
        isAllKids ? stat("Today", todayTotalSecs) : null
      ));

      const maxSecs = Math.max(60, ...days.flatMap((d) => [d.active_secs, d.budgetSecs || 0]));
      const dayMeta = days.map((d) => {
        const info = formatDayCol(d.date);
        const pct = Math.max(4, Math.round((d.active_secs / maxSecs) * 1000) / 10);
        const isOver = d.budgetSecs != null && d.active_secs > d.budgetSecs;
        let tip = `${info.full}: ${fmtSecs(d.active_secs)}`;
        if (d.budgetSecs != null) {
          tip += ` (budget ${fmtSecs(d.budgetSecs)})`;
        } else if (d.byKid && d.byKid.length > 0) {
          const parts = [...d.byKid]
            .sort((a, b) => b.active_secs - a.active_secs)
            .map((bk) => `${bk.displayName} ${fmtSecs(bk.active_secs)}`);
          tip += ` — ${parts.join(", ")}`;
        }
        return { d, info, pct, isOver, tip };
      });
      const valsRow = el("div", { class: "bar-vals" }, ...dayMeta.map(({ d, tip }) =>
        el("div", { class: "bar-val-cell", title: tip }, el("div", { class: "bar-val" }, fmtSecs(d.active_secs)))
      ));
      const plotEl = el("div", { class: "bar-plot" }, ...dayMeta.map(({ info, pct, isOver, tip }) =>
        el("div", { class: `bar-col${info.isToday ? " is-today" : ""}${isOver ? " is-over" : ""}`, title: tip },
          el("div", { class: "bar-fill", style: `height:${pct}%` })
        )
      ));
      // One line per run of days with the same budget.
      const runs = [];
      days.forEach(({ budgetSecs = null }, start) => {
        if (runs.at(-1)?.budgetSecs === budgetSecs) runs.at(-1).length += 1;
        else runs.push({ budgetSecs, start, length: 1 });
      });
      for (const { budgetSecs, start, length } of runs) {
        if (budgetSecs === null) continue;
        const pct = Math.round((budgetSecs / maxSecs) * 1000) / 10;
        const col = `(100% + 10px) / ${days.length}`; // .bar-plot has a 10px gap.
        plotEl.appendChild(el("div", { class: "bar-budget-line", style: `bottom:${pct}%;left:calc(${col} * ${start});width:calc(${col} * ${length} - 10px);` },
          // Near the top the tag goes under its line, clear of the values above the bars.
          el("span", { class: "bar-budget-tag", style: pct > 80 ? "top:4px;bottom:auto;" : null }, `${fmtSecs(budgetSecs)}${runs.length === 1 ? " budget" : ""}`)
        ));
      }
      const labelsRow = el("div", { class: "bar-labels" }, ...dayMeta.map(({ info, tip }) =>
        el("div", { class: `bar-label-cell${info.isToday ? " is-today" : ""}`, title: tip },
          el("div", { class: "bar-label" }, info.short),
          el("div", { class: "bar-sub" }, info.sub)
        )
      ));
      chartCard.appendChild(el("div", { class: "bar-chart-wrap" }, valsRow, plotEl, labelsRow));

      if (isAllKids && kidTotals.length > 0) {
        const maxKidSecs = Math.max(60, ...kidTotals.map((kt) => kt.totalSecs));
        chartCard.appendChild(el("div", { class: "kid-breakdown" },
          makeEyebrow("By Child", "7-Day Breakdown"),
          ...kidTotals.map((kt) => {
            const pct = kt.totalSecs > 0 ? Math.max(3, Math.round((kt.totalSecs / maxKidSecs) * 1000) / 10) : 0;
            return el("button", {
              type: "button",
              class: "kid-break-row",
              title: `Filter Activity to ${kt.displayName}`,
              onClick: () => selectActivityKid(kt.username),
            },
              el("div", { class: "kid-break-info" },
                el("div", { class: "kid-break-name" }, kt.displayName),
                el("div", { class: "kid-break-sub" }, `${fmtSecs(kt.todaySecs)} today`)
              ),
              el("div", { class: "kid-break-track" },
                el("div", { class: "kid-break-fill", style: `width:${pct}%` })
              ),
              el("div", { class: "kid-break-val" }, fmtSecs(kt.totalSecs))
            );
          })
        ));
      }

      // Build Apps & Games list
      const matchAppRule = (kidOv, a) => {
        const kidAppRules = kidOv?.app_rules || [];
        const [mType, prefix] = APP_KEY_PREFIXES.find(([type, p]) => type !== "category" && a.app_key.startsWith(p)) || ["binary", ""];
        const mVal = a.app_key.slice(prefix.length);
        const direct = kidAppRules.find((r) => r.match_type === mType && String(r.match_value || "").toLowerCase() === mVal.toLowerCase());
        if (direct) return { rule: direct, inherited: false, mType, mVal };
        const cat = a.category ? kidAppRules.find((r) => r.match_type === "category" && String(r.match_value || "").toLowerCase() === String(a.category).toLowerCase()) : null;
        return { rule: cat || null, inherited: Boolean(cat), mType, mVal };
      };
      const appRulePill = (match) => {
        if (!match.rule) return null;
        const r = match.rule;
        const pref = match.inherited ? `${r.label} · ` : "";
        if (r.action === "block") return makePill("danger", `${pref}Blocked`);
        if (r.action === "allow") return makePill("ok", `${pref}Allowed`);
        return makePill("ok", `${pref}${r.daily_limit_mins || 60}m/d`);
      };

      let appRows = [];
      if (isAllKids) {
        const appAgg = new Map();
        for (const k of targetKids) {
          const u = k.status.child.username;
          const dn = k.status.child.display_name;
          const rows = state.reportCache[u]?.app_usage || [];
          for (const a of rows) {
            const key = `${u}\0${a.app_key}`;
            let agg = appAgg.get(key);
            if (!agg) {
              agg = {
                username: u,
                displayName: dn,
                kidOverview: k,
                app_key: a.app_key,
                app_label: a.app_label,
                category: a.category,
                active_secs: 0,
                today_secs: 0,
                blocked_attempts: 0,
                latest_date: a.date || "",
              };
              appAgg.set(key, agg);
            }
            const secs = Number(a.active_secs || 0);
            agg.active_secs += secs;
            if (a.date === todayIso) agg.today_secs += secs;
            agg.blocked_attempts += Number(a.blocked_attempts || 0);
            if (a.date && a.date > agg.latest_date) agg.latest_date = a.date;
          }
        }
        appRows = Array.from(appAgg.values()).sort((a, b) =>
          (b.active_secs - a.active_secs) ||
          (b.blocked_attempts - a.blocked_attempts) ||
          String(b.latest_date).localeCompare(String(a.latest_date))
        );
      } else {
        const rows = state.reportCache[activeKidUsername]?.app_usage || [];
        appRows = rows.map((a) => ({
          ...a,
          username: activeKidUsername,
          displayName: activeKidName,
          kidOverview: activeKidOverview,
          latest_date: a.date,
        }));
      }

      if (appRows.length > 0) {
        const visibleApps = appRows.slice(0, isAllKids ? state.activityAppsVisible : 12);
        appsCard = el("div", { id: "sec-activity-apps", class: "card" },
          makeEyebrow("Apps & Games", isAllKids ? "All Kids · 1-Click Rules" : `${activeKidName} · 1-Click Rules`),
          ...visibleApps.map((a) => {
            const match = matchAppRule(a.kidOverview, a);
            const forSuffix = isAllKids ? ` for ${a.displayName}` : "";
            const quickApp = (action, mins) => {
              const verb = action === "block" ? "Blocked" : action === "allow" ? "Allowed" : `Limited ${mins}m/d:`;
              act("POST", `/api/kids/${enc(a.username)}/apps`, {
                label: a.app_label, match_type: match.mType, match_value: match.mVal,
                action, daily_limit_mins: mins || null,
              }, `${verb} ${a.app_label}${forSuffix}`);
            };
            const removeDirectRule = (rule) =>
              act("DELETE", `/api/apps/${enc(rule.id)}`, undefined, `Removed rule for ${rule.label}${isAllKids ? ` (${a.displayName})` : ""}`);
            const inheritedBlock = Boolean(match.rule && match.inherited && match.rule.action === "block");
            const controls = (match.rule && !match.inherited)
              ? el("div", { class: "btn-row" },
                  btn(match.rule.action === "block" ? "Unblock" : match.rule.action === "limit" ? "Remove Limit" : "Remove Rule",
                    match.rule.action === "block" ? "ok sm" : "sm", () => removeDirectRule(match.rule),
                    { title: `${match.rule.action === "block" ? "Unblock" : "Remove rule for"} ${a.app_label}${forSuffix}` }),
                  match.rule.action !== "block"
                    ? btn("Block", "danger sm", () => quickApp("block", null), { title: `Block ${a.app_label}${forSuffix}` })
                    : null
                )
              : el("div", { class: "btn-row" },
                  btn("30m/d", "sm", () => quickApp("limit", 30), { title: `Limit ${a.app_label} to 30m/day${forSuffix}` }),
                  btn("1h/d", "sm", () => quickApp("limit", 60), { title: `Limit ${a.app_label} to 1h/day${forSuffix}` }),
                  inheritedBlock
                    ? btn("Allow", "ok sm", () => quickApp("allow", null), { title: `Allow ${a.app_label} exception${forSuffix}` })
                    : btn("Block", "danger sm", () => quickApp("block", null), { title: `Block ${a.app_label}${forSuffix}` })
                );

            let usageMeta;
            if (isAllKids) {
              const parts = [];
              if (a.today_secs > 0) parts.push(`${fmtSecs(a.today_secs)} today`);
              if (a.active_secs > a.today_secs) parts.push(`${fmtSecs(a.active_secs)} (7d)`);
              else if (a.today_secs === 0 && a.active_secs > 0) parts.push(`${a.latest_date} · ${fmtSecs(a.active_secs)}`);
              else if (a.active_secs === 0 && a.latest_date) parts.push(a.latest_date);
              if (a.blocked_attempts > 0) parts.push(`${a.blocked_attempts} blocked`);
              usageMeta = parts.join(" · ");
            } else {
              usageMeta = `${a.date} · ${fmtSecs(a.active_secs)}${a.blocked_attempts > 0 ? ` · ${a.blocked_attempts} blocked` : ""}`;
            }

            return el("div", { class: "list-row activity-row" },
              el("div", {
                class: "activity-row-main",
                style: "cursor:pointer;",
                onClick: () => navigate(`rules/${enc(a.username)}/apps`),
                title: `Open ${a.displayName}'s Apps & Games rules`,
              },
                el("div", { class: "audit-row-title" },
                  el("span", null, a.app_label),
                  isAllKids ? makeKidTag(a.username, a.displayName) : null,
                  appRulePill(match)
                ),
                el("div", { class: "kid-sub mono" }, usageMeta)
              ),
              controls
            );
          }),
          isAllKids && appRows.length > visibleApps.length
            ? el("div", { class: "audit-more" },
                btn(`Show more (${appRows.length - visibleApps.length} remaining)`, "sm", () => {
                  state.activityAppsVisible += 20;
                  renderActivity();
                })
              )
            : null
        );
      }
    }

    // Websites & URLs Activity Card
    const rulesByKid = new Map();
    for (const k of targetKids) {
      const u = k.status.child.username;
      const list = k.web_rules || [];
      const map = new Map();
      for (const r of list) {
        if (r.action === "pause" && r.paused_until && new Date(r.paused_until).getTime() <= Date.now()) continue;
        map.set(String(r.domain || "").toLowerCase(), r);
      }
      rulesByKid.set(u, map);
    }
    const getKidWebRule = (username, domain) => rulesByKid.get(username)?.get(String(domain || "").toLowerCase()) || null;

    const domainAgg = new Map();
    const webVisits = [];
    for (const k of targetKids) {
      const u = k.status.child.username;
      const dn = k.status.child.display_name;
      const rep = state.reportCache[u];
      if (!rep) continue;
      for (const row of rep.web_domains || []) {
        const dom = String(row.domain || "").toLowerCase();
        if (!dom) continue;
        let agg = domainAgg.get(dom);
        if (!agg) {
          agg = { domain: dom, visits: 0, active_secs: 0, today_secs: 0, last_url: "", last_title: "", last_visited_at: null, byKid: new Map() };
          domainAgg.set(dom, agg);
        }
        const visits = Number(row.visits || 0);
        const secs = Number(row.active_secs || 0);
        agg.visits += visits;
        agg.active_secs += secs;
        if (row.date === todayIso) agg.today_secs += secs;
        if (!agg.last_visited_at || (row.last_visited_at && row.last_visited_at > agg.last_visited_at)) {
          agg.last_visited_at = row.last_visited_at || agg.last_visited_at;
          if (row.last_url) agg.last_url = row.last_url;
          if (row.last_title) agg.last_title = row.last_title;
        }
        let ke = agg.byKid.get(u);
        if (!ke) {
          ke = { username: u, displayName: dn, visits: 0, active_secs: 0, today_secs: 0, last_visited_at: null };
          agg.byKid.set(u, ke);
        }
        ke.visits += visits;
        ke.active_secs += secs;
        if (row.date === todayIso) ke.today_secs += secs;
        if (!ke.last_visited_at || (row.last_visited_at && row.last_visited_at > ke.last_visited_at)) {
          ke.last_visited_at = row.last_visited_at || ke.last_visited_at;
        }
      }
      for (const v of rep.web_visits || []) {
        webVisits.push({ ...v, username: u, displayName: dn });
      }
    }
    webVisits.sort((a, b) => String(b.visited_at || "").localeCompare(String(a.visited_at || "")));
    const mergedDomains = Array.from(domainAgg.values()).sort((a, b) => (b.active_secs - a.active_secs) || (b.visits - a.visits));

    const quickWebRule = (username, displayName, domain, action, extra, msg) =>
      act("POST", `/api/kids/${enc(username)}/web-rules`, { domain, action, ...extra }, `${msg}${isAllKids ? ` for ${displayName}` : ""}`);
    const clearWebRule = (username, displayName, rule) =>
      act("DELETE", `/api/web-rules/${enc(rule.id)}`, undefined, `Removed rule for ${rule.domain}${isAllKids ? ` (${displayName})` : ""}`);

    const webRuleControls = (username, displayName, domain) => {
      const existing = getKidWebRule(username, domain);
      const forSuffix = isAllKids ? ` for ${displayName}` : "";
      if (existing) {
        const removeLbl = existing.action === "block" ? "Unblock" : existing.action === "pause" ? "Resume" : "Remove Limit";
        return el("div", { class: "btn-row" },
          btn(removeLbl, existing.action === "block" ? "ok sm" : "sm", () => clearWebRule(username, displayName, existing),
            { title: `${removeLbl} ${domain}${forSuffix}` }),
          existing.action !== "block"
            ? btn("Ban", "danger sm", () => quickWebRule(username, displayName, domain, "block", {}, `Banned ${domain}`),
                { title: `Ban ${domain}${forSuffix}` })
            : null
        );
      }
      return el("div", { class: "btn-row" },
        btn("30m/d", "sm", () => quickWebRule(username, displayName, domain, "limit", { daily_limit_mins: 30 }, `Limited ${domain} to 30m/day`),
          { title: `Limit ${domain} to 30m/day${forSuffix}` }),
        btn("Pause 1h", "sm", () => quickWebRule(username, displayName, domain, "pause", { pause_mins: 60 }, `Paused ${domain} for 1h`),
          { title: `Pause ${domain} for 1h${forSuffix}` }),
        btn("Ban", "danger sm", () => quickWebRule(username, displayName, domain, "block", {}, `Banned ${domain}`),
          { title: `Ban ${domain}${forSuffix}` })
      );
    };

    const webRulePill = (username, domain) => {
      const r = getKidWebRule(username, domain);
      if (!r) return null;
      if (r.action === "block") return makePill("danger", "Banned");
      if (r.action === "pause") return makePill("warn", r.paused_until ? `Paused · ${fmtAuditTime(r.paused_until)}` : "Paused");
      return makePill("ok", `${r.daily_limit_mins || 30}m/d`);
    };

    const formatWebTimeParts = (obj) => {
      const parts = [];
      if (obj.today_secs > 0) parts.push(`${fmtSecs(obj.today_secs)} today`);
      if (obj.active_secs > obj.today_secs) parts.push(`${fmtSecs(obj.active_secs)} (7d)`);
      else if (obj.today_secs === 0 && obj.active_secs > 0) parts.push(fmtSecs(obj.active_secs));
      parts.push(`${obj.visits} ${obj.visits === 1 ? "visit" : "visits"}`);
      if (obj.last_visited_at) parts.push(fmtAuditTime(obj.last_visited_at));
      return parts.join(" · ");
    };

    const webListEl = el("div", null);
    const renderWebList = () => {
      clear(webListEl);
      if (!reportsLoaded) {
        webListEl.appendChild(el("div", { class: "empty" }, "Loading browsing activity..."));
        return;
      }
      const q = state.webActivitySearch.trim().toLowerCase();
      if (state.webActivityView === "urls") {
        const filtered = webVisits.filter((v) =>
          !q ||
          String(v.domain || "").toLowerCase().includes(q) ||
          String(v.url || "").toLowerCase().includes(q) ||
          String(v.title || "").toLowerCase().includes(q) ||
          String(v.browser || "").toLowerCase().includes(q) ||
          (isAllKids && (String(v.displayName || "").toLowerCase().includes(q) || String(v.username || "").toLowerCase().includes(q)))
        );
        if (filtered.length === 0) {
          webListEl.appendChild(el("div", { class: "empty" }, q ? "No matching URLs found." : "No browser history captured yet. Vesper scans Brave, Chromium, Chrome & Firefox automatically every 30s."));
          return;
        }
        for (const v of filtered.slice(0, 60)) {
          const title = (v.title || "").trim() || v.domain;
          const meta = [v.domain, v.browser, fmtAuditTime(v.visited_at)].filter(Boolean).join(" · ");
          webListEl.appendChild(el("div", { class: "list-row activity-row" },
            el("div", { class: "activity-row-main", style: "cursor:pointer;", onClick: () => copyText(v.url, "URL copied"), title: "Click to copy full URL" },
              el("div", { class: "audit-row-title" },
                el("span", null, title),
                isAllKids ? makeKidTag(v.username, v.displayName) : null,
                webRulePill(v.username, v.domain)
              ),
              el("div", { class: "url-sub" }, v.url),
              el("div", { class: "kid-sub mono" }, meta)
            ),
            webRuleControls(v.username, v.displayName, v.domain)
          ));
        }
      } else {
        const filtered = mergedDomains.filter((d) =>
          !q ||
          d.domain.includes(q) ||
          String(d.last_url || "").toLowerCase().includes(q) ||
          String(d.last_title || "").toLowerCase().includes(q) ||
          (isAllKids && Array.from(d.byKid.values()).some((ke) =>
            ke.displayName.toLowerCase().includes(q) || ke.username.toLowerCase().includes(q)
          )) ||
          webVisits.some((v) => v.domain.toLowerCase() === d.domain && (v.url.toLowerCase().includes(q) || (v.title || "").toLowerCase().includes(q)))
        );
        if (filtered.length === 0) {
          webListEl.appendChild(el("div", { class: "empty" }, q ? "No matching websites found." : "No browsing activity captured yet. Vesper scans Brave, Chromium, Chrome & Firefox automatically every 30s."));
          return;
        }
        for (const d of filtered.slice(0, 35)) {
          const isExp = state.expandedWebDomain === d.domain;
          const domVisits = webVisits.filter((v) => String(v.domain || "").toLowerCase() === d.domain);
          const kidEntries = Array.from(d.byKid.values()).sort((a, b) => (b.active_secs - a.active_secs) || (b.visits - a.visits));
          const isMultiKidDom = isAllKids && kidEntries.length > 1;
          const singleKe = kidEntries[0];
          const ruledCount = isMultiKidDom ? kidEntries.filter((ke) => Boolean(getKidWebRule(ke.username, d.domain))).length : 0;
          const toggleExp = () => { state.expandedWebDomain = isExp ? "" : d.domain; renderWebList(); };

          const rowControls = isMultiKidDom
            ? el("div", { class: "btn-row" },
                btn(isExp ? "Hide ▴" : `Per-child (${kidEntries.length}) ▾`, "sm", toggleExp, { title: `Manage ${d.domain} rules for each child` })
              )
            : webRuleControls(singleKe.username, singleKe.displayName, d.domain);

          const block = el("div", { class: "web-domain-block" },
            el("div", { class: "list-row activity-row" },
              el("div", {
                class: "activity-row-main",
                style: "cursor:pointer;",
                onClick: toggleExp,
                title: isMultiKidDom
                  ? "Click to manage per-child rules and view visited URLs"
                  : (domVisits.length > 0 ? "Click to show visited URLs on this site" : ""),
              },
                el("div", { class: "audit-row-title" },
                  el("span", { style: "color:var(--dim);font-family:var(--mono);font-size:11px;" }, isExp ? "▾" : "▸"),
                  el("span", null, d.domain),
                  ...(isAllKids ? kidEntries.map((ke) => makeKidTag(ke.username, ke.displayName)) : []),
                  !isMultiKidDom ? webRulePill(singleKe.username, d.domain) : null,
                  isMultiKidDom && ruledCount > 0 ? makePill("", `${ruledCount} ${ruledCount === 1 ? "rule" : "rules"}`) : null
                ),
                el("div", { class: "kid-sub mono" }, formatWebTimeParts(d)),
                d.last_url ? el("div", { class: "url-sub" }, d.last_title ? `${d.last_title} — ${d.last_url}` : d.last_url) : null
              ),
              rowControls
            )
          );
          if (isExp) {
            const drawer = el("div", { class: "web-url-drawer" });
            if (isMultiKidDom) {
              drawer.appendChild(el("div", { class: "web-drawer-section" }, "Per-Child Rules"));
              for (const ke of kidEntries) {
                drawer.appendChild(el("div", { class: "list-row activity-row" },
                  el("div", { class: "activity-row-main" },
                    el("div", { class: "audit-row-title" },
                      makeKidTag(ke.username, ke.displayName),
                      webRulePill(ke.username, d.domain)
                    ),
                    el("div", { class: "kid-sub mono" }, formatWebTimeParts(ke))
                  ),
                  webRuleControls(ke.username, ke.displayName, d.domain)
                ));
              }
              drawer.appendChild(el("div", { class: "web-drawer-divider" }));
              drawer.appendChild(el("div", { class: "web-drawer-section" }, "Visited URLs"));
            }
            if (domVisits.length === 0) {
              drawer.appendChild(el("div", { class: "kid-sub" }, d.last_url || "No individual URLs captured for this domain yet."));
            } else {
              for (const v of domVisits.slice(0, 15)) {
                drawer.appendChild(el("div", { class: "list-row activity-row" },
                  el("div", { class: "activity-row-main" },
                    el("div", { class: "audit-row-title", style: "font-size:12.5px;" },
                      el("span", null, (v.title || "").trim() || v.domain),
                      isAllKids ? makeKidTag(v.username, v.displayName) : null
                    ),
                    el("div", { class: "url-sub" }, v.url),
                    el("div", { class: "kid-sub mono" }, [v.browser, fmtAuditTime(v.visited_at)].filter(Boolean).join(" · "))
                  ),
                  btn("Copy", "sm", () => copyText(v.url, "URL copied"))
                ));
              }
            }
            block.appendChild(drawer);
          }
          webListEl.appendChild(block);
        }
      }
    };
    renderWebList();

    const webSearchInput = el("input", {
      type: "text",
      value: state.webActivitySearch,
      placeholder: isAllKids ? "Filter by child, domain, URL, or page title..." : "Filter by domain, URL, or page title...",
      style: "margin-bottom:8px;",
    });
    webSearchInput.addEventListener("input", () => {
      state.webActivitySearch = webSearchInput.value;
      renderWebList();
    });

    const webRulesTarget = activeKidUsername || state.selectedKid || kids[0].status.child.username;
    const webActivityCard = el("div", { id: "sec-activity-web", class: "card" },
      el("div", { class: "audit-head" },
        makeEyebrow("Websites & URLs", isAllKids ? "All Kids · Browsing Activity" : `${activeKidName} · Browsing Activity`),
        el("div", { class: "audit-filters" },
          btn(`By Website (${mergedDomains.length})`, `chip${state.webActivityView === "domains" ? " selected" : ""}`, () => {
            state.webActivityView = "domains";
            renderActivity();
          }),
          btn(`Recent URLs (${webVisits.length})`, `chip${state.webActivityView === "urls" ? " selected" : ""}`, () => {
            state.webActivityView = "urls";
            renderActivity();
          }),
          btn("Manage Rules →", "sm", () => navigate(`rules/${enc(webRulesTarget)}/apps`))
        )
      ),
      (mergedDomains.length > 0 || webVisits.length > 0) ? webSearchInput : null,
      webListEl
    );

    const allAudit = state.overview.audit || [];
    const scopedAudit = (!isAllKids && kids.length > 1 && activeKidUsername)
      ? allAudit.filter((e) => auditMatchesKid(e, activeKidUsername, activeKidName))
      : allAudit;

    const catCounts = { all: scopedAudit.length, time: 0, apps: 0, web: 0, security: 0, system: 0 };
    for (const e of scopedAudit) {
      const c = classifyAuditAction(e.action);
      catCounts[c] = (catCounts[c] || 0) + 1;
    }

    const filteredAudit = state.auditCategory === "all"
      ? scopedAudit
      : scopedAudit.filter((e) => classifyAuditAction(e.action) === state.auditCategory);
    const visibleAudit = filteredAudit.slice(0, state.auditVisibleCount);
    const activeCatLabel = (AUDIT_CATEGORIES.find((c) => c.id === state.auditCategory) || AUDIT_CATEGORIES[0]).label;

    const filterChips = el("div", { class: "audit-filters" },
      ...AUDIT_CATEGORIES.map((c) => {
        const cnt = catCounts[c.id] || 0;
        const label = cnt > 0 ? `${c.label} (${cnt})` : c.label;
        return btn(label, `chip${state.auditCategory === c.id ? " selected" : ""}`, () => {
          state.auditCategory = c.id;
          state.auditVisibleCount = 20;
          renderActivity();
        });
      })
    );

    const auditTargetRoute = (e) => {
      const a = String(e.action || "").toLowerCase();
      const matchedKid = kids.find((k) => auditMatchesKid(e, k.status.child.username, k.status.child.display_name))?.status.child.username
        || activeKidUsername
        || state.selectedKid;
      const kEnc = matchedKid ? enc(matchedKid) : "";
      if (a.startsWith("maint_job") || a.startsWith("auto_update")) return "settings/maint";
      if (a.startsWith("web_policy") && kEnc) return `rules/${kEnc}/web`;
      if ((a === "app_blocked" || a.startsWith("app_rule") || a.startsWith("web_rule")) && kEnc) return `rules/${kEnc}/apps`;
      if (a.startsWith("focus_") && kEnc) return `rules/${kEnc}/focus`;
      if ((a === "schedule_updated" || a.startsWith("holiday_")) && kEnc) return `rules/${kEnc}/schedule`;
      if (a.startsWith("remote_")) return "settings/gliff";
      if (a.startsWith("local_ai_")) return "settings/local_ai";
      if (a.startsWith("notifications_")) return "settings/alerts";
      if (a.startsWith("spoke_") || a.startsWith("hub_pairing") || a.startsWith("sync_device")) return "settings/computers";
      if (a.startsWith("tailscale_") || a.startsWith("web_lan") || a.startsWith("owner_") || a === "parent_pin_updated") return "settings/access";
      if (a.startsWith("request_")) return "requests";
      if (a === "child_added" || a === "child_removed") return "settings/accounts";
      return "";
    };

    const auditEmptyNode = () => {
      const msg = !isAllKids && kids.length > 1
        ? (state.auditCategory === "all" ? `No activity events for ${activeKidName} yet.` : `No ${activeCatLabel.toLowerCase()} events for ${activeKidName} yet.`)
        : (state.auditCategory === "all" ? "No activity events yet." : `No ${activeCatLabel.toLowerCase()} events yet.`);
      return el("div", { class: "empty" },
        msg,
        !isAllKids && kids.length > 1 && allAudit.length > 0
          ? el("span", null, " ", el("button", { type: "button", class: "inline-link", onClick: () => selectActivityKid("") }, "View all household events"))
          : null
      );
    };

    const auditCard = el("div", { id: "sec-activity-audit", class: "card" },
      el("div", { class: "audit-head" },
        makeEyebrow("Audit Trail", isAllKids ? "All Household Events" : `${activeKidName} · Recent Activity`),
        filterChips
      ),
      ...(visibleAudit.length === 0
        ? [auditEmptyNode()]
        : visibleAudit.map((e) => {
            const cat = classifyAuditAction(e.action);
            const actor = formatAuditActor(e.actor);
            const when = fmtAuditTime(e.timestamp);
            const meta = [actor, when].filter(Boolean).join(" · ");
            const pillKind = e.severity === "severe" ? "danger" : e.severity === "warn" ? "warn" : "";
            const pillText = e.severity === "info" ? cat : e.severity;
            const targetRoute = auditTargetRoute(e);
            const matchedKids = isAllKids
              ? kids.filter((k) => auditMatchesKid(e, k.status.child.username, k.status.child.display_name))
              : [];
            return el("div", {
              class: targetRoute ? "list-row clickable" : "list-row",
              onClick: targetRoute ? () => navigate(targetRoute) : null,
              title: targetRoute ? `Jump to #${targetRoute}` : "",
            },
              el("div", { style: "min-width:0;flex:1;" },
                el("div", { class: "audit-row-title" },
                  el("span", null, formatAuditAction(e.action)),
                  ...matchedKids.map((k) => makeKidTag(k.status.child.username, k.status.child.display_name)),
                  meta ? el("span", { class: "audit-meta" }, meta) : null
                ),
                el("div", { class: "kid-sub" }, e.details)
              ),
              makePill(pillKind, pillText)
            );
          })),
      filteredAudit.length > visibleAudit.length
        ? el("div", { class: "audit-more" },
            btn(`Show more (${filteredAudit.length - visibleAudit.length} remaining)`, "sm", () => {
              state.auditVisibleCount += 25;
              renderActivity();
            })
          )
        : null
    );

    mountKeepScroll(root, [pillBar, chartCard, appsCard, webActivityCard, auditCard]);
  }

  function renderSettings() {
    const root = document.getElementById("tab-settings");
    const out = [];
    const setup = state.overview.setup || { tailscale: {}, candidate_accounts: [] };
    const ts = setup.tailscale || {}, owner = setup.owner || null, kids = state.overview.children || [];
    const webAccess = setup.web_access || { local_port: 8480, local_url: "http://127.0.0.1:8480", lan_enabled: false, lan_urls: [] };
    const pwaUrl = ts.serve_url || (webAccess.lan_enabled && webAccess.lan_urls?.[0]) || window.location.origin;

    const collapsibleCard = (key, eyebrowLead, eyebrowRest, title, summaryRight, defaultOpen, ...bodyNodes) => {
      const isOpen = state.openSections[key] !== undefined ? state.openSections[key] : Boolean(defaultOpen);
      return el("div", { id: `sec-settings-${key}`, class: "card" },
        el("div", {
          class: "collapse-head",
          onClick: () => { state.openSections[key] = !isOpen; renderSettings(); },
        },
          el("div", null, makeEyebrow(eyebrowLead, eyebrowRest), el("div", { class: "row-title", style: "font-size:15px;margin-top:2px;" }, title)),
          el("div", { class: "btn-row gap-6" }, summaryRight, el("span", { class: "collapse-chevron" }, isOpen ? "▾" : "▸"))
        ),
        isOpen ? el("div", { class: "divider" }, ...bodyNodes) : null
      );
    };

    // 1. Kid's Computers (Multi-Machine Sync & 1-Click Claim — FIRST in Setup!)
    const sync = state.overview.sync || { role: "standalone", devices: [], unclaimed: [] };
    const devices = sync.devices || [], unclaimed = sync.unclaimed || [];
    const pairName = el("input", { type: "text", placeholder: "e.g. alex-laptop", value: state.pairingMachineName || "kids-pc" });
    const pairKid = el("input", { type: "text", placeholder: "e.g. alex (or alex, sam)", value: state.pairingKidName });
    const buildSpokeOneLiner = (p) => {
      const targetHub = p.hub_url || p.lan_hub_url || "https://<this-host>.<your-tailnet>.ts.net:8443";
      const safeName = (pairName.value || "kids-pc").trim().replace(/[^A-Za-z0-9._-]/g, "") || "kids-pc";
      const kidArgs = (pairKid.value || "").split(/[\s,]+/).map((k) => k.trim().replace(/[^a-z0-9_-]/g, "")).filter((k) => /^[a-z_][a-z0-9_-]{0,31}$/.test(k)).map((k) => ` --kid '${k}'`).join("");
      return `curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --spoke --hub '${targetHub}' --token '${p.sync_token}' --name '${safeName}'${kidArgs}`;
    };
    const pairCodeEl = state.hubPairing ? el("code", null, buildSpokeOneLiner(state.hubPairing)) : null;
    const tabletName = el("input", { type: "text", placeholder: "e.g. maya-tablet", value: state.tabletName || "kids-tablet" });
    const tabletKid = el("input", { type: "text", placeholder: "e.g. maya", value: state.tabletKid });
    const syncPreview = () => {
      state.pairingMachineName = pairName.value; state.pairingKidName = pairKid.value;
      if (pairCodeEl && state.hubPairing) pairCodeEl.textContent = buildSpokeOneLiner(state.hubPairing);
    };
    pairName.addEventListener("input", syncPreview);
    pairKid.addEventListener("input", syncPreview);

    const showPairDrawer = devices.length === 0 || unclaimed.length > 0 || state.showAddComputer;
    out.push(el("div", { id: "sec-settings-computers", class: unclaimed.length > 0 ? "card hotp" : "card" },
      cardHead("01 · Kid's Computers", "1-Click Claim & Multi-Machine Sync", sync.device_name || "This Host",
        `role: ${sync.role || "standalone"} · v${state.overview.version || "1.0.2"} · ${devices.length} paired`,
        el("div", { class: "btn-row gap-6" },
          makePill(sync.role === "standalone" ? "" : "ok", sync.role || "standalone"),
          sync.role !== "spoke" ? btn("Scan", "sm", () => { state.showAddComputer = true; scanForKidComputers(); }) : null,
          sync.role !== "spoke" && devices.length > 0 && unclaimed.length === 0
            ? btn(state.showAddComputer ? "Close" : "+ Add Computer", state.showAddComputer ? "sm" : "chip sm", () => { state.showAddComputer = !state.showAddComputer; renderSettings(); })
            : null
        ), true),
      ...(devices.length === 0 ? [] : [
        (() => {
          const older = devices.filter((d) => d.role !== "hub" && !d.own_key);
          return older.length === 0 ? null : el("div", { class: "kid-sub mb-8" },
            `${older.length} older ${older.length === 1 ? "device still uses" : "devices still use"} the shared household key: `
            + older.map((d) => `${d.device_name} (v${d.version}, last seen ${fmtAuditTime(d.last_seen)})`).join(", ")
            + ". Computers move to their own key by themselves once they run a current version"
            + (older.some((d) => d.platform && d.platform !== "linux") ? "; tablets move when you pair them again." : "."));
        })(),
        ...devices.map((d) => {
          const enrolledNames = new Set(kids.map((k) => k.status.child.username));
          const ownerU = (owner?.username || "").toLowerCase();
          const newUsers = (d.local_users || []).filter((u) => u.username && !enrolledNames.has(u.username) && u.username.toLowerCase() !== ownerU);
          return el("div", { class: "list-row", style: "flex-wrap:wrap;gap:8px;" },
            el("div", null, el("div", { class: "row-title" }, d.device_name),
              d.refused_at ? el("div", { class: "kid-sub", style: "color:var(--danger)" }, `Refused at ${fmtAuditTime(d.refused_at)}: ${d.refused_reason || "another computer syncs as this one"}`) : null,
              d.unconfirmed_children?.length ? el("div", { class: "kid-sub" }, `Waiting for your OK: ${d.unconfirmed_children.map((n) => kids.find((k) => k.status.child.username === n)?.status.child.display_name || n).join(", ")}. Limits and screen time already count here; requests, unlocks and Time Bank use from this computer wait until you allow them.`) : null,
              el("div", { class: "kid-sub mono" }, `${d.device_id} · v${d.version}${d.platform && d.platform !== "linux" ? ` · ${d.platform === "ipados" ? "iPadOS" : d.platform === "ios" ? "iOS" : titleCaseToken(d.platform)}` : ""}${d.ssh_host || d.lan_ip ? ` · ${d.ssh_host || d.lan_ip}` : ""}${d.active_users?.length ? ` · active: ${d.active_users.join(", ")}` : ""}`)),
            el("div", { class: "btn-row gap-6" },
              ...newUsers.map((u) => btn(`+ Enroll ${u.display_name || u.username}${u.admin ? " (administrator)" : ""}`, "hot sm", () => enrollChildWithPreset(u.username, u.display_name || u.username, state.enrollPreset, d))),
              ...(d.unconfirmed_children || []).map((name) => {
                const label = kids.find((k) => k.status.child.username === name)?.status.child.display_name || name;
                return btn(`Allow ${label} here`, "hot sm", () => act("POST", `/api/sync/devices/${enc(d.device_id)}/children`, { username: name }, `${d.device_name} now manages ${label}`));
              }),
              d.platform && d.platform !== "linux" ? makePill("plan", d.platform === "ipados" ? "iPadOS" : d.platform === "ios" ? "iOS" : titleCaseToken(d.platform)) : null,
              d.gliff_ready ? makePill("ok", "Gliff") : null,
              makePill(d.online ? "ok" : "", d.online ? "Online" : "Offline"),
              confirmBtn("confirmRemoveDevice", d.device_id, "Remove", "danger sm", "Confirm Remove",
                () => act("DELETE", `/api/sync/devices/${enc(d.device_id)}`, undefined, `Removed ${d.device_name}`, { onSuccess: () => { state.confirmRemoveDevice = ""; } }))
            )
          );
        }),
      ]),
      sync.role !== "spoke" && showPairDrawer ? el("div", { class: devices.length > 0 ? "divider" : "" },
        el("div", { class: "row-title", style: "margin-bottom:4px;" }, "Add a Kid's Computer"),
        el("div", { class: "kid-sub mb-8" }, "Run this in a terminal on your kid's computer, from a parent's account. It works on every Linux that Vesper supports. Then click Claim here and type the code that the computer shows."),
        codeLine(INSTALL_CMD, "Install command copied", "Copy", "mb-10"),
        el("div", { class: "btn-row gap-6 mb-10" },
          makePill(ts.serve_active ? "ok" : "", ts.serve_active ? "Tailscale Discovery: ON" : "Tailscale Discovery: OFF"),
          makePill(webAccess.lan_enabled ? "ok" : "warn", webAccess.lan_enabled ? "Home Wi-Fi Discovery: ON" : "Home Wi-Fi Discovery: OFF")
        ),
        homeWifiHelp(setup),
        unclaimed.length === 0
          ? el("div", { class: "empty", style: "margin:6px 0;" }, "Waiting for an unclaimed Vesper computer on Tailscale or Home Wi-Fi…")
          : el("div", null, ...unclaimed.map((u) => renderUnclaimedRow(u, renderSettings))),
        el("div", { class: "btn-row mt-10" },
          btn(state.showManualPairing ? "Hide Manual 1-Line Command" : "Manual 1-Line Command (Advanced)", "sm", () => { state.showManualPairing = !state.showManualPairing; renderSettings(); }),
          sync.role === "hub"
            ? confirmBtn("confirmRotateToken", true, "Rotate Sync Token", "sm", "Confirm Rotate Token", () => {
                state.confirmRotateToken = false;
                act("POST", "/api/sync/rotate-token", {}, "Hub sync token rotated");
              })
            : null
        ),
        sync.role === "hub" ? el("div", { class: "kid-sub mt-8" }, "Rotating the sync token cuts off only devices that still use it. Computers and tablets with their own key keep syncing, so use Remove next to a lost one.") : null,
        state.showManualPairing ? el("div", { class: "divider" },
          el("form", {
            onSubmit: (e) => {
              e.preventDefault();
              state.pairingMachineName = pairName.value.trim() || "kids-pc";
              state.pairingKidName = pairKid.value.trim();
              const kids = state.pairingKidName.split(/[\s,]+/).map((k) => k.trim()).filter((k) => /^[a-z_][a-z0-9_-]{0,31}$/.test(k));
              act("POST", "/api/sync/pairing", { device_name: state.pairingMachineName, kids }, "Hub pairing command ready", { onSuccess: (res) => { state.hubPairing = res.data?.payload || null; } });
            },
          },
            el("div", { class: "form-grid two" }, field("Kid's machine name", pairName), field("Child Linux username", pairKid)),
            el("div", { class: "btn-row mt-10" }, submitBtn(state.hubPairing ? "Refresh Pairing Command" : "Generate Manual Spoke Command", "hot sm"))
          ),
          state.hubPairing ? el("div", { class: "mt-10" },
            el("div", { class: "code-line" }, pairCodeEl, btn("Copy", "sm", () => copyText(buildSpokeOneLiner(state.hubPairing), "Kid machine 1-liner copied")))
          ) : null,
          el("form", {
            class: "divider",
            onSubmit: (e) => {
              e.preventDefault();
              state.tabletName = tabletName.value.trim() || "kids-tablet";
              state.tabletKid = tabletKid.value.trim();
              const kids = /^[a-z_][a-z0-9_-]{0,31}$/.test(state.tabletKid) ? [state.tabletKid] : [];
              act("POST", "/api/sync/pairing", { device_name: state.tabletName, kids }, "Tablet pairing text ready", { onSuccess: (res) => { state.tabletPairing = res.data?.payload || null; } });
            },
          },
            el("div", { class: "kid-sub" }, "Android tablet: paste the pairing text into Paste Pairing JSON in the Vesper app, and run the ADB command once to make Vesper the Device Owner. Each text pairs one tablet and must be used within 24 hours."),
            el("div", { class: "form-grid two mt-10" }, field("Tablet name", tabletName), field("Child Linux username", tabletKid)),
            el("div", { class: "btn-row mt-10" }, submitBtn(state.tabletPairing ? "Make New Tablet Pairing Text" : "Make Tablet Pairing Text", "sm"))
          ),
          state.tabletPairing ? el("div", { class: "form-grid mt-10" },
            codeLine(JSON.stringify({
              vesper_pair: true,
              hub_url: state.tabletPairing.hub_url || state.tabletPairing.lan_hub_url || "",
              sync_token: state.tabletPairing.sync_token || "",
              device_name: state.tabletName || "kids-tablet",
              child_username: state.tabletKid || undefined,
            }), "Tablet pairing text copied", "Copy Tablet Pairing Text"),
            codeLine("adb shell dpm set-device-owner dev.deusvult.vesper/.dpc.VesperAdminReceiver", "ADB Device Owner command copied", "Copy ADB Command")
          ) : null
        ) : null
      ) : null
    ));

    // 2. Household Child Accounts
    const uInput = el("input", { type: "text", placeholder: "Linux username (e.g. alex)", required: "true" });
    const dInput = el("input", { type: "text", placeholder: "Display name (e.g. Alex)" });
    const localCands = setup.candidate_accounts || [];
    const showAccountDrawer = kids.length === 0 || localCands.length > 0 || state.showAddAccount;
    out.push(el("div", { id: "sec-settings-accounts", class: "card" },
      el("div", { class: "card-head", style: "margin-bottom:8px;align-items:center;" },
        makeEyebrow("02 · Household Accounts", `${kids.length} enrolled`),
        kids.length > 0 && localCands.length === 0
          ? btn(state.showAddAccount ? "Close" : "+ Add Account", state.showAddAccount ? "sm" : "chip sm", () => { state.showAddAccount = !state.showAddAccount; renderSettings(); })
          : null
      ),
      ...(kids.length === 0 ? [el("div", { class: "empty" }, "No enrolled child accounts yet (kids on separate PCs are auto-enrolled when you Claim their PC above).")]
        : kids.map((k) => {
            const c = k.status.child;
            return el("div", { class: "list-row" },
              el("div", { class: "kid-id clickable", onClick: () => navigate(`rules/${enc(c.username)}`), title: `Open rules for ${c.display_name}` }, el("div", { class: "avatar sm" }, initials(c.display_name)),
                el("div", null, el("div", { class: "kid-name", style: "font-size:14px;" }, c.display_name), el("div", { class: "kid-sub mono" }, c.uid >= 1000000 ? `@${c.username} · remote device` : `@${c.username} · uid ${c.uid}`))),
              confirmBtn("confirmRemoveKid", c.username, "Remove", "danger sm", "Confirm Remove",
                () => act("DELETE", `/api/kids/${enc(c.username)}`, undefined,
                  (state.overview.local_ai?.key_holders || []).some((h) => h.username === c.username)
                    ? `Unenrolled ${c.display_name}. A copy of the Local AI key ${c.display_name} saved keeps working until the key is changed.`
                    : `Unenrolled ${c.display_name}`,
                  { onSuccess: () => { state.confirmRemoveKid = ""; } }), null)
            );
          })),
      showAccountDrawer ? el("div", { class: kids.length > 0 ? "divider" : "mt-8" },
        el("div", { class: "kid-sub mb-8" }, "Starter preset for new child accounts:"),
        presetChips(renderSettings),
        candidateButtons(localCands),
        el("form", {
          onSubmit: async (e) => { e.preventDefault(); if (await enrollChildWithPreset(uInput.value, dInput.value, state.enrollPreset)) { uInput.value = ""; dInput.value = ""; state.showAddAccount = false; } },
        }, el("div", { class: "form-grid two" }, field("Linux username", uInput), field("Display name", dInput)), el("div", { class: "btn-row mt-12" }, submitBtn("Enroll Child", "hot sm")))
      ) : null
    ));

    // 3. Collapsible: Access, Ownership & Parent PIN
    const ownerEdit = el("input", { type: "text", placeholder: "Guardian display name", value: owner ? owner.display_name : "" });
    const pinInput = pinInputEl("New PIN, 6 or more digits");
    // The owner can replace a forgotten PIN over Tailscale. Everyone else types the current one.
    const isOwner = state.overview.auth_mode === "tailscale" && owner?.tailscale_login?.toLowerCase() === state.overview.actor?.toLowerCase();
    const currentPin = setup.pin_configured && !isOwner ? pinInputEl("Current PIN") : null;
    const claimPin = !owner && setup.pin_configured ? pinInputEl("Parent PIN") : null;
    const lanPort = el("input", { type: "number", min: "1024", max: "65535", value: String(webAccess.local_port || 8480), style: "max-width:110px;" });
    const portInput = el("input", { type: "number", min: "443", max: "65535", value: String(ts.serve_port || 8443), style: "max-width:110px;" });
    const guardianTokens = state.overview.guardian_tokens || [];
    const tokenLabelInput = el("input", { type: "text", placeholder: "e.g. Parent Laptop", maxlength: "64" });
    const hubConnectUrl = (ts.serve_active && pwaUrl) ? pwaUrl : (webAccess.lan_urls?.[0] || "https://<hub-host>.ts.net:8443");
    const accessNeedsAttention = !owner || !setup.pin_configured || (!ts.serve_active && !webAccess.lan_enabled);
    out.push(collapsibleCard("access", "03 · Access & Security", "PIN · Wi-Fi · Tailscale · Parents' Computers",
      owner ? `${owner.display_name} (@${owner.username})` : "Unclaimed Household",
      el("div", { class: "btn-row gap-6" },
        makePill(setup.pin_configured ? "ok" : "warn", setup.pin_configured ? "PIN Set" : "No PIN"),
        webAccess.lan_enabled ? makePill("ok", "LAN On") : null,
        makePill(ts.serve_active ? "ok" : "", ts.serve_active ? "Tailscale On" : "Tailscale Off")
      ),
      accessNeedsAttention,
      el("div", { class: "form-grid two" },
        foundHub(setup) ? el("div", null,
          el("div", { class: "kid-sub" }, `Your family already has a Vesper Hub: ${foundHub(setup)}.`),
          el("div", { class: "btn-row mt-8" }, btn("Choose What This Computer Is", "sm", () => navigate("overview")))
        ) : el("form", { onSubmit: (e) => { e.preventDefault(); claimOwner(ownerEdit.value, false, claimPin); } },
          field("Primary Guardian Name", ownerEdit),
          claimPin ? el("div", { class: "mt-10" }, field("Parent PIN", claimPin)) : null,
          el("div", { class: "btn-row mt-8" }, submitBtn(owner ? "Update Owner" : "Claim Ownership", owner ? "sm" : "hot sm", { disabled: state.busyTailscale }))
        ),
        el("form", { onSubmit: (e) => { e.preventDefault(); act("POST", "/api/settings/pin", { pin: pinInput.value, current_pin: currentPin?.value }, "Parent PIN updated"); pinInput.value = ""; if (currentPin) currentPin.value = ""; } },
          currentPin ? field("Current Parent PIN", currentPin) : null,
          el("div", { class: currentPin ? "mt-10" : "" }, field(currentPin ? "New Parent PIN" : "Parent PIN (local unlocks & LAN login)", pinInput)),
          el("div", { class: "btn-row mt-8" }, submitBtn(setup.pin_configured ? "Rotate PIN" : "Set PIN", setup.pin_configured ? "sm" : "hot sm"))
        )
      ),
      el("div", { class: "divider" },
        el("div", { class: "card-head", style: "margin-bottom:6px;" },
          el("div", null, el("div", { class: "row-title" }, "Home Wi-Fi (LAN) Console & Discovery"),
            el("div", { class: "kid-sub" }, webAccess.lan_enabled ? (webAccess.lan_urls?.[0] || "Active on LAN") : "Loopback only (127.0.0.1:8480). Enable to reach from phone or pair non-Tailscale PCs.")),
          el("div", { class: "btn-row gap-6" },
            lanPort,
            btn(webAccess.lan_enabled ? "Disable LAN" : "Enable LAN", webAccess.lan_enabled ? "danger sm" : "hot sm", () =>
              setHomeWifi(!webAccess.lan_enabled, Number(lanPort.value) || 8480), { disabled: state.busyWifi }),
            state.overview.auth_mode === "cookie" ? btn("Sign Out", "sm", () => act("POST", "/api/auth/logout", {}, null, { refresh: false, onSuccess: signedOut })) : null
          )
        ),
        webAccess.lan_problem === "firewall" ? homeWifiHelp(setup) : null
      ),
      el("div", { class: "divider" },
        el("div", { class: "card-head", style: "margin-bottom:6px;" },
          el("div", null, el("div", { class: "row-title" }, "Tailscale Serve (Automatic HTTPS + Anywhere Access)"),
            el("div", { class: "kid-sub mono" }, ts.serve_active ? pwaUrl : (ts.dns_name ? `${ts.dns_name} (ready)` : "Optional: install Tailscale for zero open LAN ports")),
            ts.serve_active ? btn(state.showPhoneGuide ? "Hide Phone Tip" : "Install on Phone", "sm mt-8", () => { state.showPhoneGuide = !state.showPhoneGuide; renderSettings(); }) : null),
          el("div", { class: "btn-row gap-6" },
            ts.serve_active ? btn("Copy URL", "sm", () => copyText(pwaUrl, "PWA URL copied")) : null,
            portInput,
            btn(state.busyTailscale ? "Applying…" : ts.serve_active ? "Update Port" : "Enable Tailscale", "hot sm",
              () => configureTailscale(portInput.value, false), { disabled: state.busyTailscale || !ts.installed }),
            ts.serve_active ? btn("Disable", "danger sm", () => configureTailscale(ts.serve_port || 8443, true), { disabled: state.busyTailscale }) : null
          )
        ),
        ts.serve_active && state.showPhoneGuide ? el("div", { class: "hint" }, "On iPhone/Android (connected to Tailscale): open ", el("span", { class: "mono", style: "color:var(--fg);" }, pwaUrl), " in Safari/Chrome → Share / Menu → Add to Home Screen.") : null
      ),
      sync.role !== "spoke" ? el("div", { class: "divider", id: "sec-parent-tokens" },
        el("div", { class: "row-title", style: "margin-bottom:4px;" }, "Parents' Computers"),
        el("div", { class: "kid-sub mb-8" }, "To manage Vesper from another computer, install Vesper there and run this. It shows a code, and Overview asks you to allow it."),
        codeLine("vesperctl login", "Sign-in command copied", "Copy Command", "mb-8"),
        ...(state.createdGuardianToken ? [
          el("div", { class: "card subtle-notice mb-10", style: "padding:12px 14px;" },
            el("div", { class: "card-head", style: "margin-bottom:6px;" },
              el("div", { class: "row-title" }, `New Token: ${state.createdGuardianToken.label}`),
              makePill("warn", "Shown Once")
            ),
            codeLine(`printf '%s\\n' '${state.createdGuardianToken.token}' | vesperctl login '${hubConnectUrl}'`, "Parent login command copied", "Copy Command", "mb-8"),
            btn("Dismiss Token", "sm", () => { state.createdGuardianToken = null; renderSettings(); })
          )
        ] : []),
        ...(guardianTokens.length === 0
          ? [el("div", { class: "kid-sub mb-8" }, "No other computers are signed in.")]
          : guardianTokens.map((t) => el("div", { class: "list-row" },
              el("div", null,
                el("div", { class: "row-title" }, t.label),
                el("div", { class: "kid-sub mono" }, `created ${fmtAuditTime(t.created_at)} · ${t.last_used_at ? `last used ${fmtAuditTime(t.last_used_at)}` : "never used"}`)
              ),
              btn("Sign Out", "danger sm", () => act("DELETE", `/api/tokens/${enc(t.id)}`, undefined, `Signed out ${t.label}`))
            ))),
        btn(state.showManualToken ? "Hide Token" : "Use a Token Instead (Advanced)", "sm mt-8", () => { state.showManualToken = !state.showManualToken; renderSettings(); }),
        state.showManualToken ? el("form", {
          class: "mt-8",
          onSubmit: (e) => {
            e.preventDefault();
            const label = tokenLabelInput.value.trim();
            if (!label) return;
            act("POST", "/api/tokens", { label }, `Created Guardian token '${label}'`, {
              onSuccess: (res) => {
                tokenLabelInput.value = "";
                const p = res.data?.payload;
                if (p && p.token && p.record) state.createdGuardianToken = { token: p.token, label: p.record.label };
              },
            });
          },
        }, el("div", { class: "btn-row" }, el("div", { style: "flex:1;min-width:200px;" }, tokenLabelInput), submitBtn("+ Create Parent Token", "hot sm"))) : null
      ) : null
    ));

    // 4. Collapsible: System Updates & Remote App Installs
    const maint = state.overview.maint || { devices: [], jobs: [] };
    const maintDevices = maint.devices || [], maintJobs = maint.jobs || [];
    const pkgTargetDevices = maintDevices.filter((d) => !isSelfManagedHost(d) || (isDeclarativeHost(d) && d.has_flatpak));
    const totalPending = maintDevices.reduce((a, d) => a + (d.pending_system_updates || 0) + (d.pending_flatpak_updates || 0), 0);
    const anyReboot = maintDevices.some((d) => d.reboot_required);
    const anyRunning = maintDevices.some((d) => Boolean(d.active_job_id));
    const devSelect = el("select", null, ...(pkgTargetDevices.length > 0 ? pkgTargetDevices : maintDevices).map((d) => el("option", { value: d.device_id }, `${d.device_name}${d.is_local ? " (this host)" : d.online ? " (online)" : " (offline)"}`)));
    const srcSelect = el("select", null, el("option", { value: "system" }, "System package (pacman / apt / dnf)"), el("option", { value: "flatpak" }, "Flatpak (Flathub App ID)"));
    const pkgInput = el("input", { type: "text", class: "mono", placeholder: "e.g. blender, vlc, or org.gimp.GIMP", required: "true" });
    const triggerMaint = (payload, msg) => act("POST", "/api/maint/jobs", payload, msg);
    const fmtMaint = (j) => j.action === "install_package" && j.source !== "flatpak" && j.package_name === "vesper" ? "Update Vesper" : ({ check_updates: "Check Updates", system_update: "System & Omarchy Update", reboot: "Reboot Machine", health_check: "Health Check",
      install_package: `Install ${j.package_name || "app"} (${j.source || "system"})`, remove_package: `Remove ${j.package_name || "app"} (${j.source || "system"})` }[j.action] || j.action);
    const maintPill = (s) => makePill({ succeeded: "ok", failed: "danger", running: "warn" }[s] || "", { succeeded: "Succeeded", failed: "Failed", running: "Running" }[s] || "Queued");
    const runPkgAction = async (action, verb) => {
      const pkg = pkgInput.value.trim();
      if (!pkg) { showToast(`Enter a package name or Flatpak ID to ${verb}`); return; }
      await triggerMaint({ device_id: devSelect.value || pkgTargetDevices[0]?.device_id || maintDevices[0]?.device_id || null, action, source: srcSelect.value, package_name: pkg }, `Queued ${verb} of ${pkg}`);
      pkgInput.value = "";
    };
    const hubVerSet = state.overview.version || "";
    const relInfo = maint.release || { current_version: hubVerSet, latest_version: null, update_available: false, auto_update: { enabled: false, only_when_idle: true, include_spokes: true } };
    const maintTargetVer = targetVersion();
    const autoPol = relInfo.auto_update || { enabled: false, only_when_idle: true, include_spokes: true };
    const autoEn = makeCheckbox(autoPol.enabled === true, "Auto-update Vesper when a new signed release is published (never the whole system)");
    const autoIdle = makeCheckbox(autoPol.only_when_idle !== false, "Only auto-update when no kids are actively using a PC (recommended)");
    const autoSpokes = makeCheckbox(autoPol.include_spokes !== false, "Include paired kids' computers");
    const anyOutdated = maintDevices.some((d) => !d.is_local && isOutdated(d));
    const updatableOutdated = maintDevices.filter(canUpdateNow);
    const maintBadgeText = relInfo.update_available ? `v${relInfo.latest_version} Ready`
      : anyReboot ? "Reboot Needed" : totalPending > 0 ? `${totalPending} Updates` : anyOutdated ? "Outdated Spoke" : "Up to Date";
    out.push(collapsibleCard("maint", "04 · System Maintenance", "Updates & App Installs Without Giving Kids Sudo", "Remote Updates & App Installs",
      makePill(relInfo.update_available || anyReboot || totalPending > 0 || anyOutdated ? "warn" : "ok", maintBadgeText),
      anyRunning || totalPending > 0 || relInfo.update_available || anyOutdated,
      thisPcUpdateCard(renderSettings),
      el("div", { class: "sub-box mb-10" },
        el("div", { class: "card-head", style: "margin-bottom:8px;" },
          el("div", null,
            el("div", { class: "row-title" }, "Vesper Releases & Safe Auto-Update"),
            el("div", { class: "kid-sub mono" }, `Installed: v${relInfo.current_version || hubVerSet} · Latest: ${relInfo.latest_version ? `v${relInfo.latest_version}` : "not checked yet"}${relInfo.update_available ? " · UPDATE AVAILABLE" : ""}${relInfo.source ? ` (${relInfo.source})` : ""}`)
          ),
          el("div", { class: "btn-row gap-6" },
            btn("Check Release", "sm", () => act("POST", "/api/maint/check-release", {}, (res) => {
              const r = res?.data?.payload;
              return r?.update_available ? `Vesper v${r.latest_version} is available!` : `Up to date (v${r?.current_version || hubVerSet})`;
            })),
            updatableOutdated.length > 0 && (relInfo.update_available || anyOutdated)
              ? btn(updatableOutdated.length > 1 ? `Update All (${updatableOutdated.length})` : updateLabel(updatableOutdated), "hot sm", () => act("POST", "/api/maint/update-all", { only_outdated: true }, `Queued Vesper v${maintTargetVer} update`))
              : null
          )
        ),
        el("form", {
          class: "form-grid",
          onSubmit: (e) => {
            e.preventDefault();
            act("POST", "/api/maint/auto-update", {
              enabled: autoEn.input.checked,
              only_when_idle: autoIdle.input.checked,
              include_spokes: autoSpokes.input.checked,
            }, autoEn.input.checked ? "Safe auto-updates enabled" : "Auto-updates disabled");
          },
        },
          autoEn.row, autoIdle.row, autoSpokes.row,
          el("div", { class: "btn-row" }, submitBtn("Save Auto-Update", "sm"))
        )
      ),
      ...maintDevices.map((d) => {
        const pend = (d.pending_system_updates || 0) + (d.pending_flatpak_updates || 0);
        const devVer = installedVersion(d);
        const declarative = isDeclarativeHost(d);
        const mobile = isMobileHost(d);
        const selfManaged = declarative || mobile;
        const outdated = isOutdated(d);
        const fullFirst = needsFullUpdateFirst(relInfo, d);
        const waiting = maintJobs.find((j) => j.id === d.active_job_id && j.waits_for);
        const mobileLabel = d.platform === "ipados" ? "iPadOS" : d.platform === "ios" ? "iOS" : "Android";
        const osLabel = d.is_omarchy
          ? `Omarchy (${d.pkg_manager}${d.has_flatpak ? " + flatpak" : ""})`
          : mobile
            ? `${mobileLabel} (app self-updates)`
            : declarative
              ? isDockerHost(d) ? "Docker" : `NixOS (declarative${d.has_flatpak ? " + flatpak" : ""})`
              : `${d.distro || "Linux"} (${d.pkg_manager}${d.has_flatpak ? " + flatpak" : ""})`;
        // An update replaces the tray's files, but the one that is running stays until the desktop restarts.
        const tray = d.online && d.is_omarchy ? d.tray_version : null;
        const oldTray = Boolean(tray) && semverNewer(devVer, tray);
        const statusTail = selfManaged
          ? `${devVer ? ` · v${devVer}` : ""}${!d.is_local && !d.online ? " · offline" : ""}${d.reboot_required ? " · REBOOT NEEDED" : ""}`
          : `${devVer ? ` · v${devVer}` : ""}${!d.is_local && !d.online ? " · offline" : ""}${outdated ? " · OUTDATED" : ""} · ${pend} pending${d.reboot_required ? " · REBOOT NEEDED" : ""}`;
        return el("div", { class: "list-row", style: "flex-wrap:wrap;gap:8px;" },
          el("div", { style: "min-width:0;max-width:100%;" },
            el("div", { class: "row-title" }, `${d.device_name}${d.is_local ? " · This Host" : ""}`),
            el("div", { class: "kid-sub mono" }, `${osLabel}${statusTail}`),
            oldTray ? el("div", { class: "kid-sub" }, `The tray still runs v${tray}. Restart this computer to finish the update to v${devVer}.`) : null,
            isDockerHost(d) ? el("div", { class: "kid-sub mt-10" },
              `${semverNewer(targetVersion(), devVer) ? `v${targetVersion()} is ready. ` : ""}To update this Hub, run this on its server, in the folder with compose.yaml:`,
              codeLine(DOCKER_UPDATE_COMMAND, "Update command copied")) : null,
            fullFirst ? el("div", { class: "kid-sub" }, "Needs one full system update. After that, Update Now works.") : null,
            waiting ? el("div", { class: "kid-sub" }, `The update waits until ${waiting.waits_for.child} may use the computer or signs out (until ${fmtAuditTime(waiting.waits_for.until)} at the latest). Sending it now could log ${waiting.waits_for.child} out and lose unsaved work.`) : null
          ),
          el("div", { class: "btn-row gap-6" },
            selfManaged
              ? makePill(mobile ? "plan" : "", mobile ? mobileLabel : isDockerHost(d) ? "Docker" : "Declarative")
              : btn("Check", "sm", () => triggerMaint({ device_id: d.device_id, action: "check_updates" }, `Checking updates on ${d.device_name}`), { disabled: Boolean(d.active_job_id) }),
            selfManaged
              ? null
              : waiting
                ? confirmBtn("confirmSendNow", waiting.id, "Send Now", "sm", "Confirm Send",
                    () => { state.confirmSendNow = ""; act("POST", `/api/maint/jobs/${enc(waiting.id)}/now`, {}, `Sending the update to ${d.device_name}`); })
              : d.active_job_id
                ? btn("Running…", "sm", () => {}, { disabled: true })
                : outdated && !fullFirst
                  ? btn("Update Now", "hot sm", () => triggerMaint({ device_id: d.device_id, action: "install_package", source: "system", package_name: "vesper" }, `Queued Vesper update on ${d.device_name}`), { title: "Updates only Vesper" })
                  : null,
            selfManaged || d.active_job_id
              ? null
              : btn("Full System Update", fullFirst ? "hot sm" : "sm", () => triggerMaint({ device_id: d.device_id, action: "system_update" }, `Queued full system update on ${d.device_name}`), { title: "Updates every package on this machine" }),
            selfManaged
              ? null
              : confirmBtn("confirmRebootDevice", d.device_id, "Reboot", d.reboot_required ? "danger sm" : "sm", "Confirm Reboot",
                  () => { state.confirmRebootDevice = ""; triggerMaint({ device_id: d.device_id, action: "reboot" }, `Reboot scheduled for ${d.device_name}`); })
          )
        );
      }),
      el("div", { class: "divider" },
        el("div", { class: "kid-sub mb-8", style: "font-weight:500;" }, "Install or Remove Approved Package / Flatpak"),
        el("form", { onSubmit: (e) => { e.preventDefault(); runPkgAction("install_package", "install"); } },
          el("div", { class: "form-grid two" }, field("Target machine", devSelect), field("Package source", srcSelect)),
          el("div", { class: "inline-form mt-10" }, pkgInput, submitBtn("Install", "hot sm"), btn("Remove", "danger sm", () => runPkgAction("remove_package", "removal")))
        )
      ),
      maintJobs.length > 0 ? el("div", { class: "divider" },
        el("div", { class: "kid-sub mb-8", style: "font-weight:500;" }, `Recent Maintenance Jobs (${maintJobs.length})`),
        ...maintJobs.slice(0, 8).map((j) => {
          const exp = state.expandedMaintJob === j.id;
          return el("div", { style: "padding:8px 0;border-bottom:1px solid var(--line);" },
            el("div", { class: "list-row", style: "border:none;padding:0;" },
              el("div", null, el("div", { style: "font-weight:500;font-size:13px;" }, `${fmtMaint(j)} · ${j.device_name}`), el("div", { class: "kid-sub mono" }, j.summary || j.status)),
              el("div", { class: "btn-row gap-6" }, maintPill(j.status),
                j.log_tail ? btn(exp ? "Hide Log" : "Log", "sm", () => { state.expandedMaintJob = exp ? "" : j.id; renderSettings(); }) : null)
            ),
            exp ? el("pre", { class: "mono log-pre" }, j.log_tail || "(no output yet)") : null
          );
        })
      ) : null
    ));

    // 5. Collapsible: Remote Screen Assist (Gliff)
    const remote = state.overview.remote || { keys: [], children: [] };
    const keyCount = (remote.keys || []).length, onFor = (remote.children || []).filter((c) => c.enabled).length;
    const keyLabel = el("input", { type: "text", maxlength: "48", placeholder: "Guardian name (e.g. Dad)", required: "true" });
    const keyPub = el("input", { type: "text", class: "mono", placeholder: "ssh-ed25519 AAAA... guardian@laptop", required: "true" });
    out.push(collapsibleCard("gliff", "05 · Remote Screen Assist", "Omarchy-First via Gliff", "Parent Screen View & Assist",
      makePill(onFor ? "ok" : "", onFor ? `On For ${onFor}` : "Off"),
      false,
      el("div", { class: "kid-sub mb-12" }, "See and control a child's screen from a computer that has Vesper and Gliff, which Omarchy includes. Click View Screen while the child is using their computer. Their bar shows that you are viewing. Vesper asks you first, and shares your clipboard only if you choose that."
        + (onTouchDevice() ? " Phones and tablets can't view." : "")),
      el("div", { class: "kid-sub mb-8", style: "font-weight:500;" }, "Child Remote Access"),
      ...((remote.children || []).length === 0 ? [el("div", { class: "empty" }, "Enroll a child account first to enable Gliff screen assist.")]
        : remote.children.map((rk) => {
            const pcs = rk.computers || [], pcNow = remotePcInUse(rk.username);
            return el("div", { class: "list-row" },
              el("div", { style: "min-width:0;" }, el("div", { class: "row-title" }, rk.display_name),
                rk.active_session ? el("div", { class: "kid-sub" }, `${rk.active_session.guardian_name} is viewing now`) : null,
                pcs.length === 0 ? el("div", { class: "kid-sub" }, "No computer to view. Tablets can't share their screen.") : null,
                ...pcs.map((pc) => el("div", { class: "kid-sub", style: pc.problem ? "color:var(--warn);" : "" },
                  pc.problem || `${pc.device_name}: ${pc.in_use ? "in use now" : pc.online ? "ready, not in use" : "offline"}`))),
              el("div", { class: "btn-row gap-6" },
                ...(rk.enabled && pcNow && !pcNow.problem && !onTouchDevice() ? [viewBtn("View Screen", "hot sm", rk.username)] : []),
                pcs.length === 0 && !rk.enabled ? null : btn(rk.enabled ? "Disable" : "Enable", rk.enabled ? "danger sm" : "ok sm", () =>
                  act("POST", `/api/kids/${enc(rk.username)}/remote`, { enabled: !rk.enabled }, `${!rk.enabled ? "Enabled" : "Disabled"} Gliff screen assist for ${rk.display_name}`))
              )
            );
          })),
      el("div", { class: "divider" },
        el("div", { class: "kid-sub mb-8", style: "font-weight:500;" }, `Authorized Guardian SSH Keys (${keyCount})`),
        ...(keyCount === 0 ? [el("div", { class: "empty" }, "None yet. A parent's computer adds its own the first time it views a screen.")]
          : remote.keys.map((k) => el("div", { class: "list-row" },
              el("div", null, el("div", { class: "row-title" }, k.label),
                el("div", { class: "kid-sub mono" }, k.public_key.length > 56 ? `${k.public_key.slice(0, 32)}…${k.public_key.slice(-18)}` : k.public_key)),
              btn("Remove", "danger sm", () => act("DELETE", `/api/remote/keys/${enc(k.id)}`, undefined, `Removed guardian key "${k.label}"`))
            ))),
        el("form", {
          class: "mt-10",
          onSubmit: (e) => {
            e.preventDefault();
            act("POST", "/api/remote/keys", { label: keyLabel.value.trim(), public_key: keyPub.value.trim() }, "Guardian SSH key added",
              { onSuccess: () => { keyLabel.value = ""; keyPub.value = ""; } });
          },
        }, el("div", { class: "form-grid two" }, field("Guardian name (shown on child's bar)", keyLabel), field("SSH public key", keyPub)),
          el("div", { class: "btn-row mt-10" }, submitBtn("Add Guardian Key", "hot sm")))
      )
    ));

    // 6. Collapsible: Phone Notifications & Weekly Digest
    const notif = state.overview.notifications || {};
    const hookInput = el("input", { type: "url", value: notif.webhook_url || "", placeholder: "https://ntfy.your-tailnet.ts.net/vesper" });
    const pwaInput = el("input", { type: "url", value: notif.pwa_url || pwaUrl, placeholder: "https://host.your-tailnet.ts.net:8443" });
    const onReqsBox = makeCheckbox(notif.on_requests !== false, "Notify on kid time & app unlock requests");
    const onSecBox = makeCheckbox(notif.on_security_alerts !== false, "Notify on security alerts (e.g. failed Parent PIN attempts)");
    const weeklyDigestBox = makeCheckbox(notif.weekly_digest === true, "Send automated Sunday evening 7-day family summary");
    const quietStartIn = el("input", { type: "time", value: notif.quiet_start || "" });
    const quietEndIn = el("input", { type: "time", value: notif.quiet_end || "" });
    const cooldownSel = el("select", null,
      el("option", { value: "0" }, "Instant (every request)"),
      el("option", { value: "5" }, "Calm — at most once every 5m per child"),
      el("option", { value: "10" }, "Calm — at most once every 10m per child"),
      el("option", { value: "15" }, "Calm — at most once every 15m per child"),
      el("option", { value: "30" }, "Calm — at most once every 30m per child")
    );
    cooldownSel.value = String(notif.min_request_interval_mins || 0);
    const hasQuiet = Boolean(notif.quiet_start && notif.quiet_end);
    const alertPhones = state.overview.alert_phones || [], myPhone = alertPhoneId();
    const alertsOn = Boolean(notif.webhook_url || alertPhones.length);
    // Open for families who use a service, and where it is the only choice. Toggled in place to keep unsaved edits.
    const serviceFields = el("div", { class: "form-grid two mt-10" },
      field("ntfy or webhook address", hookInput),
      field("Address that tapping an alert opens", pwaInput));
    const serviceBtn = btn("", "sm mt-10", () => showService(!state.showAlertService));
    const showService = (open) => {
      state.showAlertService = open;
      serviceFields.style.display = open ? "" : "none";
      serviceBtn.textContent = open ? "Hide Alert Service" : "Use an Alert Service Instead (Advanced)";
    };
    showService(state.showAlertService ?? Boolean(notif.webhook_url || (!ts.serve_url && !canGetAlertsHere())));
    out.push(collapsibleCard("alerts", "06 · Alerts", "Requests & Warnings", "Phone Alerts & Quiet Hours",
      makePill(alertsOn ? "ok" : "", alertsOn ? (hasQuiet ? `On · Quiet ${notif.quiet_start}–${notif.quiet_end}` : "On") : "Off"),
      false,
      thisDeviceAlerts(alertPhones, ts.serve_url),
      ...alertPhones.filter((p) => p.id !== myPhone).map((p) => el("div", { class: "list-row" },
        el("div", null,
          el("div", { class: "row-title" }, p.name),
          el("div", { class: "kid-sub" }, `${p.login} · added ${fmtAuditTime(p.added_at)}`)
        ),
        btn("Remove", "danger sm", () => turnOffAlerts(p))
      )),
      notif.webhook_url && alertPhones.length ? el("div", { class: "kid-sub mt-8" }, "Your alert service below gets every alert too. To stop that, clear its address and save.") : null,
      el("div", { class: "divider" }),
      el("form", {
        onSubmit: (e) => {
          e.preventDefault();
          const qs = quietStartIn.value.trim() || null;
          const qe = quietEndIn.value.trim() || null;
          if ((qs && !qe) || (!qs && qe)) {
            showToast("Set both quiet-hours start and end (or clear both)");
            return;
          }
          act("PUT", "/api/settings/notifications", {
            webhook_url: hookInput.value.trim(),
            pwa_url: pwaInput.value.trim(),
            on_requests: onReqsBox.input.checked,
            on_security_alerts: onSecBox.input.checked,
            weekly_digest: weeklyDigestBox.input.checked,
            quiet_start: qs,
            quiet_end: qe,
            min_request_interval_mins: Number(cooldownSel.value) || 0,
          }, "Notification settings saved");
        },
      },
        el("div", { class: "form-grid" },
          onReqsBox.row,
          onSecBox.row,
          weeklyDigestBox.row
        ),
        el("div", { class: "form-grid two mt-10" },
          el("div", { class: "field" }, el("span", null, "Quiet hours for request pushes (optional)"), el("div", { class: "time-range" }, quietStartIn, el("span", { class: "time-sep" }, "to"), quietEndIn)),
          field("Request alert pacing (5-kid calm mode)", cooldownSel)
        ),
        serviceBtn,
        serviceFields,
        el("div", { class: "btn-row mt-12" },
          submitBtn("Save Alerts", "hot sm"),
          btn("Send Test", "sm", () => act("POST", "/api/settings/notifications/test", undefined, "Test notification sent", { refresh: false })),
          btn("Send Weekly Summary", "sm", () => act("POST", "/api/settings/notifications/digest", undefined, "Weekly summary sent", { refresh: false }))
        )
      )
    ));

    // 7. Collapsible: Advanced (Co-Guardians, Rewards & Backup)
    const coGuardians = setup.co_guardians || [];
    const coGuardianInput = el("input", { type: "email", placeholder: "parent2@example.com (Tailscale login)" });
    const currentPresets = setup.reward_presets || [{ label: "Chores", minutes: 30 }, { label: "Reading", minutes: 30 }, { label: "Homework", minutes: 15 }];
    const presetsInput = el("input", { type: "text", value: currentPresets.map((p) => `${p.label}:${p.minutes}`).join(", "), placeholder: "Chores:30, Reading:30, Homework:15" });
    const importInput = el("input", { type: "file", accept: ".json,application/json", style: "display:none;" });
    importInput.addEventListener("change", async () => {
      const file = importInput.files?.[0];
      if (!file) return;
      try {
        const res = await api("POST", "/api/backup/import", JSON.parse(await file.text()));
        const p = res.data?.payload;
        showToast(p ? `Imported backup (${p.children_updated} updated, ${p.children_skipped} skipped)` : "Backup imported");
        refreshOverview();
      } catch (err) { showToast(`Import failed: ${err.message}`); } finally { importInput.value = ""; }
    });
    out.push(collapsibleCard("advanced", "07 · Advanced", "Co-Guardians · Rewards · Backup · Migration", "Household & Security Options",
      makePill("", "Optional"),
      false,
      el("div", { class: "kid-sub mb-8", style: "font-weight:500;" }, "Co-Guardians (Additional Tailscale Logins)"),
      ...(coGuardians.length === 0
        ? [el("div", { class: "kid-sub mb-8" }, "Only the Primary Owner can open the Tailscale console right now.")]
        : coGuardians.map((cg) => el("div", { class: "list-row" }, el("span", { class: "mono", style: "font-size:13px;" }, cg),
            btn("Remove", "danger sm", () => act("DELETE", `/api/setup/guardians/${enc(cg)}`, undefined, `Removed Co-Guardian ${cg}`))))),
      el("form", {
        class: "mt-8",
        onSubmit: (e) => {
          e.preventDefault();
          const login = coGuardianInput.value.trim();
          if (login) act("POST", "/api/setup/guardians", { login }, `Added Co-Guardian ${login}`, { onSuccess: () => { coGuardianInput.value = ""; } });
        },
      }, el("div", { class: "btn-row" }, el("div", { style: "flex:1;min-width:200px;" }, coGuardianInput), submitBtn("+ Add Co-Guardian", "hot sm"))),
      el("form", {
        class: "divider",
        onSubmit: (e) => {
          e.preventDefault();
          const parsed = presetsInput.value.split(",").map((p) => p.trim()).filter(Boolean)
            .map((p) => { const [l, m] = p.split(":"); return { label: (l || "").trim(), minutes: Number((m || "").trim()) }; })
            .filter((p) => p.label && Number.isFinite(p.minutes) && p.minutes > 0);
          if (parsed.length === 0) { showToast("Use format: Chores:30, Reading:30, Homework:15"); return; }
          act("PUT", "/api/settings/rewards", { presets: parsed }, "Quick-grant reward presets saved");
        },
      }, field("Overview Quick-Grant Reward Presets (Label:Minutes)", presetsInput), el("div", { class: "btn-row mt-8" }, submitBtn("Save Reward Presets", "sm"))),
      el("div", { class: "divider" },
        el("div", { class: "row-title", style: "margin-bottom:4px;" }, "Portable Config Backup & Restore"),
        el("div", { class: "kid-sub mb-8" }, "Export or restore schedules, app rules, web filters, Co-Guardians, and reward presets (never includes PINs or tokens)."),
        el("div", { class: "btn-row" },
          el("a", { class: "btn sm", href: "/api/backup/export", download: "vesper-backup.json" }, "Export Backup (.json)"),
          btn("Import Backup (.json)", "sm", () => importInput.click()),
          importInput
        )
      ),
      sync.role !== "spoke" ? (() => {
        const redirectInput = el("input", {
          type: "url",
          class: "mono",
          value: sync.redirect_hub_url || "",
          placeholder: "https://new-hub.your-tailnet.ts.net:8443",
        });
        return el("div", { class: "divider", id: "sec-hub-migration" },
          el("div", { class: "card-head", style: "margin-bottom:6px;" },
            el("div", null,
              el("div", { class: "row-title" }, "Hub Server Migration & Spoke Cutover"),
              el("div", { class: "kid-sub" }, "Export an encrypted full snapshot (DB, PIN, sync token, history) with CLI, import on the new server, then redirect paired Spokes automatically.")
            ),
            sync.redirect_hub_url ? makePill("warn", "Redirect Active") : null
          ),
          codeLine("vesperctl hub export vesper-hub.vesper", "Hub export command copied", "Copy Export", "mb-8"),
          codeLine("vesperctl hub import vesper-hub.vesper", "Hub import command copied", "Copy Import", "mb-10"),
          el("form", {
            onSubmit: (e) => {
              e.preventDefault();
              const url = redirectInput.value.trim();
              if (!url) return;
              act("POST", "/api/sync/redirect", { new_hub_url: url }, `Spoke migration redirect set to ${url}`);
            },
          },
            field("Redirect Paired Spokes to New Hub URL", redirectInput),
            el("div", { class: "btn-row mt-8 gap-6" },
              submitBtn(sync.redirect_hub_url ? "Update Redirect" : "Redirect Spokes", "hot sm"),
              sync.redirect_hub_url ? btn("Clear Redirect", "danger sm", () => act("POST", "/api/sync/redirect", { new_hub_url: null }, "Spoke migration redirect cleared")) : null
            )
          )
        );
      })() : null
    ));

    // 8. Collapsible: Local AI. One switch per child; the parent computer with the model does the rest.
    const localAi = state.overview.local_ai || { host: null, host_report: null, children: [] };
    const aiHost = localAi.host || null;
    const aiReport = localAi.host_report || {};
    const aiModels = aiHost && Array.isArray(aiHost.models) ? aiHost.models : [];
    const aiKids = localAi.children || [];
    const aiHostName = aiHost ? aiHost.host : (aiReport.host || "the parent computer");
    // The worst laptop decides, so a child is only "Ready" where they can use it.
    const aiState = (entry) => {
      if (!entry.policy.enabled) return { kind: "mute", pill: "Off", text: "" };
      if (aiReport.problem) return { kind: "warn", pill: "Needs You", text: aiReport.problem };
      if (aiModels.length === 0) {
        return { kind: "warn", pill: "Turning On", text: "Waiting for the parent computer with the AI model. Sign in to it. If none has a model yet, set one up there in Omarchy's Agents panel." };
      }
      const laptops = (entry.laptops || []).filter((l) => l.online);
      const bad = laptops.find((l) => l.check.result !== "ok");
      if (!bad) {
        return laptops.length > 0
          ? { kind: "ok", pill: "Ready", text: `Works on ${laptops.map((l) => l.device_name).join(", ")}.` }
          : { kind: "mute", pill: "On", text: "Not checked from this child's laptop yet." };
      }
      const why = {
        no_tailscale: `${bad.device_name} is not signed in to Tailscale.`,
        unreachable: `${bad.device_name} can't reach ${aiHostName}. If ${aiHostName} is on, your Tailscale access rules probably block it.`,
        model_off: `The model on ${aiHostName} is not running. Start it there in Omarchy's Agents panel.`,
        refused: `${aiHostName} refused the key from ${bad.device_name}. Restart the model there to send the new key.`,
      }[bad.check.result] || "The model did not answer.";
      const rule = bad.check.result === "unreachable" && bad.check.tailscale_ip && aiReport.tailscale_ip
        ? `{"src": ["${bad.check.tailscale_ip}"], "dst": ["${aiReport.tailscale_ip}"], "ip": ["tcp:443"]},`
        : "";
      return { kind: "warn", pill: "Needs You", text: why, rule };
    };
    const aiStates = aiKids.map(aiState);
    const aiOn = aiStates.filter((s) => s.pill !== "Off");
    const aiWorst = aiOn.find((s) => s.kind === "warn");
    const aiPill = aiWorst ? makePill("warn", aiWorst.pill) : (aiOn.length > 0 ? makePill("ok", `${aiOn.length} On`) : makePill("mute", "Off"));
    const saveAi = (entry, change, msg) => act("POST", `/api/kids/${enc(entry.username)}/local-ai`, { ...entry.policy, ...change }, msg);
    // Turning a child off removes the key from their laptop, but not a copy they saved.
    const aiHolders = localAi.key_holders || [];
    const aiHadKey = (username) => aiHolders.some((h) => h.username === username);
    const aiSaved = aiHolders.filter((h) => !aiKids.some((e) => e.username === h.username && e.policy.enabled));
    const aiSavedHosts = [...new Set(aiSaved.map((h) => h.host))];
    const aiSavedNote = (name) => `A copy of the key ${name} saved keeps working until the key is changed.`;

    const aiAdvanced = (entry) => {
      const pol = entry.policy;
      const harnessSel = el("select", { style: "width:auto;", "aria-label": `App for ${entry.display_name}` },
        el("option", { value: "auto" }, "Harness: Auto (Pi → OMP)"),
        el("option", { value: "pi" }, "Harness: Pi"),
        el("option", { value: "omp" }, "Harness: OMP")
      );
      harnessSel.value = pol.preferred_harness || "auto";
      const ompAutoBox = makeCheckbox(pol.omp_auto_approve === true, "Allow OMP --auto-approve");
      const recipeBoxes = aiModels.map((m) => ({
        recipe: m.recipe,
        box: makeCheckbox(pol.allowed_recipes.length === 0 || pol.allowed_recipes.includes(m.recipe), m.name),
      }));
      const save = () => {
        let allowed = pol.allowed_recipes;
        if (recipeBoxes.length > 0) {
          const picked = recipeBoxes.filter((rb) => rb.box.input.checked).map((rb) => rb.recipe);
          // The Hub reads an empty list as every model, so "none ticked" is never saved as one.
          if (picked.length === 0) { showToast(`Tick at least one model, or turn Local AI off for ${entry.display_name}`); return; }
          allowed = picked.length === recipeBoxes.length ? [] : picked;
        }
        saveAi(entry, { allowed_recipes: allowed, preferred_harness: harnessSel.value, omp_auto_approve: ompAutoBox.input.checked }, `Updated Local AI for ${entry.display_name}`);
      };
      return el("div", { class: "sub-box", "data-ai-advanced": entry.username },
        el("div", { class: "row-title" }, entry.display_name),
        el("div", { class: "btn-row mt-8 gap-6", style: "flex-wrap:wrap;align-items:center;" }, harnessSel, ompAutoBox.row),
        recipeBoxes.length > 0
          ? el("div", { class: "btn-row mt-8 gap-6", style: "flex-wrap:wrap;" }, ...recipeBoxes.map((rb) => rb.box.row))
          : null,
        el("div", { class: "btn-row mt-8" }, btn("Save Model & Harness Settings", "sm", save))
      );
    };

    out.push(collapsibleCard(
      "local_ai",
      "08 · Local AI",
      "AI on Your Own Computer",
      "Local AI",
      aiPill,
      false,
      el("div", { class: "kid-sub mb-12" }, "Turn a child on and their laptop can use the AI model on your computer. It runs there, not in the cloud."),
      ...(aiKids.length === 0
        ? [el("div", { class: "empty" }, "Add a child first.")]
        : aiKids.map((entry, i) => {
            const st = aiStates[i];
            const on = makeCheckbox(entry.policy.enabled, entry.display_name);
            on.row.classList.add("switch");
            on.input.setAttribute("role", "switch");
            on.input.addEventListener("change", async () => {
              const want = on.input.checked;
              const msg = want || !aiHadKey(entry.username)
                ? `Local AI is ${want ? "on" : "off"} for ${entry.display_name}`
                : `Local AI is off for ${entry.display_name}. ${aiSavedNote(entry.display_name)}`;
              const saved = await saveAi(entry, { enabled: want }, msg);
              if (!saved) on.input.checked = !want;
            });
            return el("div", { class: "list-row", style: "flex-direction:column;align-items:stretch;gap:8px;" },
              el("div", { class: "btn-row", style: "justify-content:space-between;align-items:center;" }, on.row, makePill(st.kind, st.pill)),
              st.text ? el("div", { class: "kid-sub" }, st.text) : null,
              st.rule
                ? el("div", { class: "sub-box", style: "margin-top:0;" },
                    el("div", { class: "kid-sub" }, "Add this line to \"grants\" in Tailscale's access rules, then save. Vesper checks again within a minute."),
                    el("code", { class: "mono", style: "display:block;margin:8px 0;overflow-wrap:anywhere;" }, st.rule),
                    el("div", { class: "btn-row gap-6" },
                      btn("Copy Rule", "hot sm", () => copyText(st.rule, "Copied the rule")),
                      el("a", { class: "btn sm", href: "https://login.tailscale.com/admin/acls/file", target: "_blank", rel: "noopener" }, "Open Tailscale Rules")
                    )
                  )
                : null
            );
          })),
      ...aiSavedHosts.map((host) => {
        const names = aiSaved.filter((h) => h.host === host).map((h) => h.display_name);
        return el("div", { class: "sub-box", "data-ai-saved-key": "" },
          el("div", { class: "kid-sub" },
            `${names.join(", ")} had the key to ${host}'s model. ${aiSavedNote(names.length === 1 ? names[0] : "they")}`),
          el("div", { class: "kid-sub mt-8", style: "opacity:0.8;" },
            `To change it, replace ~/.config/omarchy/agent-local/key on ${host} and restart the model there. Children you allow get the new key by themselves.`));
      }),
      aiHost || aiOn.length > 0
        ? el("div", { class: "btn-row mt-10" },
            btn(state.aiAdvanced ? "Hide Advanced" : "Advanced", "sm", () => { state.aiAdvanced = !state.aiAdvanced; renderSettings(); }))
        : null,
      ...(state.aiAdvanced && (aiHost || aiOn.length > 0)
        ? [
            aiHost
              ? el("div", { class: "sub-box" },
                  el("div", { class: "row-title" }, `${aiHost.host} · ${aiHost.dns}`),
                  el("div", { class: "btn-row mt-8 gap-6" }, ...aiModels.map((m) => makePill(m.unit === "active" ? "ok" : "mute", `${m.name} (${m.unit})`))),
                  el("div", { class: "btn-row mt-10 gap-6" },
                    btn("Copy Publish Command", "sm", () => copyText("vesperctl ai publish", "Copied: vesperctl ai publish")),
                    btn("Stop Sharing with Family", "danger sm", () =>
                      act("POST", "/api/local-ai/clear", {}, "Local AI is off for every child")))
                )
              : null,
            ...aiKids.filter((e) => e.policy.enabled).map(aiAdvanced),
          ]
        : [])
    ));

    mountKeepScroll(root, out);
  }

  function setLiveLabel(live, text, mobileText = text) {
    document.getElementById("sseDot").classList.toggle("live", live);
    document.getElementById("sseLabel").textContent = text;
    document.getElementById("mobileLivePill").className = `pill ${live ? "ok" : "warn"} mobile-live`;
    document.getElementById("mobileSseLabel").textContent = mobileText;
  }

  function signedOut() {
    state.liveStream?.close();
    state.liveStream = null;
    state.sseConnected = false;
    state.signedOutAfter = state.overviewRequests;
    setLiveLabel(false, "Signed Out");
    setAuthGate(true, "Signed out");
  }

  function connectSse() {
    if (state.sseConnected) return;
    state.sseConnected = true;
    const es = state.liveStream = new EventSource("/api/events");
    es.onopen = () => {
      setLiveLabel(true, "Live");
      if (state.sseDisconnectedOnce) { state.sseDisconnectedOnce = false; refreshOverview(true); }
    };
    // The browser reconnects by itself, except after an HTTP error, which closes the stream for good.
    const reopen = () => setTimeout(async () => {
      if (state.liveStream !== es) return; // Signed out, or already reconnected.
      await refreshOverview(true);
      const gateShown = !document.getElementById("authGate").classList.contains("hidden");
      if (!state.sseConnected && !gateShown) reopen();
    }, 3000);
    es.onerror = () => {
      if (es.readyState === EventSource.CLOSED) { state.sseConnected = false; reopen(); }
      state.sseDisconnectedOnce = true;
      setLiveLabel(false, "Reconnecting", "Syncing");
    };
    es.addEventListener("vesper", (ev) => {
      try {
        const p = JSON.parse(ev.data);
        if (p.event === "theme_changed" && p.theme) { applyTheme(p.theme); return; }
        if (p.event === "request_created" && p.request) showToast(`${p.request.username} requested +${p.request.requested_mins}m`);
        else if (p.event === "security_alert") showToast(`Security alert: ${p.message}`);
        else if (p.event === "remote_session_changed") showToast(`${p.guardian_name || "Guardian"} ${p.active ? "started" : "stopped"} viewing ${p.username}`);
        else if (p.event === "maint_job_updated" && p.job && (p.job.status === "succeeded" || p.job.status === "failed")) showToast(`${p.job.device_name}: ${p.job.summary || p.job.status}`);
        else if (p.event === "sign_ins_changed" && p.computer) showToast(`${p.computer} wants to sign in as a parent — see Overview`);
        else if (p.event === "unclaimed_devices_changed" && p.count > 0) showToast("New unclaimed Vesper computer found — open Setup to connect");
        else if (p.event === "release_checked" && p.update_available && p.latest_version) showToast(`Vesper v${p.latest_version} is available!`);
      } catch (_) {}
      refreshOverview(true);
    });
  }

  document.addEventListener("input", (e) => {
    if (e.target.closest("#tab-rules, #tab-settings")) state.unsaved = true;
  });
  document.querySelectorAll(".nav-btn").forEach((b) => b.addEventListener("click", () => navigate(b.dataset.tab)));
  document.getElementById("refreshBtn").addEventListener("click", () => refreshOverview(false));
  window.addEventListener("hashchange", () => {
    // Going back to the address the console was opened with (no hash) means Overview.
    const route = window.location.hash || "overview";
    if (state.overview) applyRoute(route, { fromHash: true }); else state.pendingRoute = route;
  });
  document.addEventListener("keydown", (e) => {
    const tag = (e.target?.tagName || "").toUpperCase();
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || e.metaKey || e.ctrlKey || e.altKey) return;
    const tabMap = { "1": "overview", "2": "requests", "3": "rules", "4": "activity", "5": "settings" };
    if (tabMap[e.key]) navigate(tabMap[e.key]);
    else if (e.key === "r" || e.key === "R") { refreshOverview(); showToast("Refreshed"); }
  });

  const authForm = document.getElementById("authForm");
  if (authForm) {
    authForm.addEventListener("submit", async (e) => {
      e.preventDefault();
      const inp = document.getElementById("authPinInput"), errEl = document.getElementById("authError"), b = document.getElementById("authSubmitBtn");
      const pin = inp ? inp.value.trim() : "";
      if (!pin) return;
      if (b) b.disabled = true;
      if (errEl) errEl.textContent = "";
      try {
        await api("POST", "/api/auth/login", { pin });
        if (inp) inp.value = "";
        setAuthGate(false);
        await refreshOverview(false);
      } catch (err) { if (errEl) errEl.textContent = err.message || "Sign-in failed"; }
      finally { if (b) b.disabled = false; }
    });
  }

  if ("serviceWorker" in navigator) navigator.serviceWorker.register("/sw.js").catch(() => {});

  (async function bootstrap() {
    const hash = window.location.hash || "";
    if (hash.startsWith("#ticket=")) {
      const rest = hash.slice("#ticket=".length);
      const nextIdx = rest.indexOf("&next=");
      const ticket = decodeURIComponent(nextIdx >= 0 ? rest.slice(0, nextIdx) : rest);
      const initialRoute = nextIdx >= 0 ? decodeURIComponent(rest.slice(nextIdx + "&next=".length)) : "";
      const cleanUrl = window.location.pathname + window.location.search + (initialRoute ? `#${initialRoute.replace(/^#\/?/, "")}` : "");
      try { history.replaceState(null, "", cleanUrl); } catch (_) {}
      state.pendingRoute = initialRoute;
      if (ticket) {
        try { await api("POST", "/api/auth/ticket", { ticket }); }
        catch (err) { setAuthGate(true, err.message || "Launch ticket expired — sign in with Parent PIN"); return; }
      }
    } else {
      state.pendingRoute = hash;
    }
    await refreshOverview(false);
  })();
  // Time used on the kids' devices sends no live update of its own.
  setInterval(() => { if (state.sseConnected && !document.hidden) refreshOverview(true); }, 60000);
})();
