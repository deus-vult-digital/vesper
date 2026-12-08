(() => {
  "use strict";

  const SCHEDULE_PRESETS = [
    { id: "younger", label: "Younger (1h / 2h)", wd: 60, we: 120, wdStart: "07:00", wdEnd: "19:30", weStart: "07:30", weEnd: "20:00", dns: "1.1.1.3" },
    { id: "balanced", label: "Balanced (2h / 3h)", wd: 120, we: 180, wdStart: "07:00", wdEnd: "20:30", weStart: "07:30", weEnd: "21:30", dns: "1.1.1.3" },
    { id: "teen", label: "Teen (3h / 4h)", wd: 180, we: 240, wdStart: "07:00", wdEnd: "22:00", weStart: "08:00", weEnd: "23:00", dns: "1.1.1.3" },
    { id: "unlimited", label: "Unlimited", wd: null, we: null, wdStart: "00:00", wdEnd: "23:59", weStart: "00:00", weEnd: "23:59", dns: null },
  ];

  const DNS_PROVIDERS = [
    { id: "cloudflare", label: "Cloudflare Family", sub: "1.1.1.3 · Malware + Adult", ip: "1.1.1.3" },
    { id: "opendns", label: "OpenDNS Family", sub: "208.67.222.123 · Safe", ip: "208.67.222.123" },
    { id: "quad9", label: "Quad9", sub: "9.9.9.9 · Malware", ip: "9.9.9.9" },
    { id: "custom", label: "Custom / AdGuard", sub: "Local DNS IP", ip: "" },
  ];

  const QUICK_APP_RULES = [
    { label: "Limit All Games (1h/d)", ruleLabel: "All Games", match_type: "category", match_value: "games", action: "limit", daily_limit_mins: 60 },
    { label: "Block Discord", ruleLabel: "Discord", match_type: "flatpak", match_value: "com.discordapp.Discord", action: "block", daily_limit_mins: null },
    { label: "Limit Browsers (1h/d)", ruleLabel: "Web Browsers", match_type: "category", match_value: "browsers", action: "limit", daily_limit_mins: 60 },
    { label: "Block Terminals", ruleLabel: "Terminals", match_type: "category", match_value: "terminals", action: "block", daily_limit_mins: null },
  ];

  const DOMAIN_BUNDLES = [
    { label: "+ Short Video", domains: ["tiktok.com", "youtube.com/shorts"] },
    { label: "+ Social Media", domains: ["instagram.com", "snapchat.com", "x.com", "reddit.com"] },
    { label: "+ Gaming Portals", domains: ["roblox.com", "poki.com", "crazygames.com"] },
  ];

  const state = {
    tab: "overview",
    overview: null,
    selectedKid: "",
    enrollPreset: "balanced",
    reportCache: {},
    installedApps: null,
    loadingApps: false,
    showAppPicker: false,
    appFilterSource: "all",
    appSearch: "",
    confirmRemoveKid: "",
    confirmRebootDevice: "",
    expandedMaintJob: "",
    focusPickerKid: "",
    focusPauseBudget: true,
    connectingDeviceId: "",
    showManualPairing: false,
    hubPairing: null,
    pairingMachineName: "kids-pc",
    pairingKidName: "",
    sseConnected: false,
    busyTailscale: false,
    showPhoneGuide: false,
    toastTimer: null,
  };

  function el(tag, attrs, ...children) {
    const node = document.createElement(tag);
    if (tag === "form" || tag === "input") {
      node.setAttribute("autocomplete", "off");
      node.setAttribute("data-1p-ignore", "true");
      node.setAttribute("data-lpignore", "true");
      node.setAttribute("data-bwignore", "true");
      node.setAttribute("data-form-type", "other");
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
      if (child === null || child === undefined || child === false) continue;
      node.appendChild(typeof child === "string" ? document.createTextNode(child) : child);
    }
    return node;
  }

  function clear(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  function fmtSecs(secs) {
    if (secs === null || secs === undefined) return "Unlimited";
    const m = Math.ceil(Number(secs) / 60);
    if (m <= 0) return "0m";
    const h = Math.floor(m / 60);
    const rem = m % 60;
    return h > 0 ? `${h}h ${String(rem).padStart(2, "0")}m` : `${rem}m`;
  }

  function initials(name) {
    const clean = (name || "?").trim();
    const parts = clean.split(/\s+/).filter(Boolean);
    if (parts.length >= 2) return (parts[0][0] + parts[1][0]).toUpperCase();
    return clean.slice(0, 2).toUpperCase();
  }

  function showToast(msg) {
    const t = document.getElementById("toast");
    t.textContent = msg;
    t.setAttribute("aria-hidden", "false");
    t.classList.add("visible");
    clearTimeout(state.toastTimer);
    state.toastTimer = setTimeout(() => {
      t.classList.remove("visible");
      t.setAttribute("aria-hidden", "true");
    }, 3000);
  }

  function isEditingForm() {
    const active = document.activeElement;
    if (!active || !active.tagName) return false;
    const tag = active.tagName.toUpperCase();
    return tag === "INPUT" || tag === "SELECT" || tag === "TEXTAREA";
  }

  async function copyText(text, label) {
    try {
      await navigator.clipboard.writeText(text);
      showToast(label || "Copied to clipboard");
    } catch (_) {
      showToast("Select and copy manually");
    }
  }

  async function api(method, path, body) {
    const opts = { method, headers: {} };
    if (body !== undefined) {
      opts.headers["Content-Type"] = "application/json";
      opts.body = JSON.stringify(body);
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

  function makePill(kind, text) {
    const cls = kind ? `pill ${kind}` : "pill";
    return el("span", { class: cls }, el("i"), text);
  }

  function makeEyebrow(lead, rest) {
    return el("div", { class: "eyebrow caps" }, el("b", null, lead), rest ? ` · ${rest}` : "");
  }

  function makeCheckbox(checked, text) {
    const input = el("input", { type: "checkbox" });
    input.checked = Boolean(checked);
    const row = el("label", { class: "check-row" }, input, el("i"), text);
    return { input, row };
  }

  function setupProgress(setup) {
    const ownerDone = Boolean(setup && setup.owner && setup.owner.username);
    const tsDone = Boolean(setup && setup.tailscale && setup.tailscale.serve_active);
    const pinDone = Boolean(setup && setup.pin_configured);
    const kidDone = Boolean(setup && setup.child_count > 0);
    const completed = [ownerDone, tsDone, pinDone, kidDone].filter(Boolean).length;
    return { ownerDone, tsDone, pinDone, kidDone, completed, total: 4, allDone: completed === 4 };
  }

  async function claimOwner(displayName, enableTailscale) {
    if (state.busyTailscale) return;
    state.busyTailscale = true;
    renderCurrentTab();
    try {
      await api("POST", "/api/setup/claim-owner", {
        display_name: (displayName || "").trim() || null,
        enable_tailscale: Boolean(enableTailscale),
        https_port: 8443,
      });
      showToast("Primary guardian claimed");
      await refreshOverview();
    } catch (err) {
      showToast(err.message);
    } finally {
      state.busyTailscale = false;
      renderCurrentTab();
    }
  }

  async function configureTailscale(port, disable) {
    if (state.busyTailscale) return;
    state.busyTailscale = true;
    renderCurrentTab();
    try {
      await api("POST", "/api/setup/tailscale", {
        https_port: Number(port) || 8443,
        disable: Boolean(disable),
      });
      showToast(disable ? "Tailscale Serve disabled" : `Tailscale Serve active on :${Number(port) || 8443}`);
      await refreshOverview();
    } catch (err) {
      showToast(err.message);
    } finally {
      state.busyTailscale = false;
      renderCurrentTab();
    }
  }

  async function enrollChildWithPreset(username, displayName, presetId) {
    const cleanUser = username.trim();
    if (!cleanUser) {
      showToast("Enter a Linux username");
      return false;
    }
    try {
      await api("POST", "/api/kids", {
        username: cleanUser,
        display_name: (displayName || "").trim() || null,
      });

      const preset = SCHEDULE_PRESETS.find((p) => p.id === presetId);
      if (preset) {
        const toWin = (s, e) => (s === "00:00" && e === "23:59") ? [] : [{ start: `${s}:00`, end: `${e}:00` }];
        await api("PUT", `/api/kids/${encodeURIComponent(cleanUser)}/schedule`, {
          schedules: [
            { day_mask: 0b0011111, daily_limit_mins: preset.wd, allowed_windows: toWin(preset.wdStart, preset.wdEnd) },
            { day_mask: 0b1100000, daily_limit_mins: preset.we, allowed_windows: toWin(preset.weStart, preset.weEnd) },
          ],
        });
        if (preset.dns) {
          await api("PUT", `/api/kids/${encodeURIComponent(cleanUser)}/web-filter`, {
            enabled: true,
            dns_server: preset.dns,
            block_doh_dot: true,
            apply_browser_policies: false,
            force_safe_search: true,
            disable_incognito: true,
            disable_devtools: false,
            blocked_domains: [],
            allowed_domains: [],
          });
        }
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

  function hexToRgbTriplet(hex) {
    if (typeof hex !== "string" || !/^#[0-9a-fA-F]{6}$/.test(hex)) return null;
    const r = parseInt(hex.slice(1, 3), 16);
    const g = parseInt(hex.slice(3, 5), 16);
    const b = parseInt(hex.slice(5, 7), 16);
    return `${r}, ${g}, ${b}`;
  }

  function applyTheme(theme) {
    if (!theme || typeof theme !== "object") return;
    const root = document.documentElement;
    const mode = theme.mode === "light" ? "light" : "dark";
    root.setAttribute("data-theme-mode", mode);

    const setHex = (name, val, withRgb) => {
      if (typeof val !== "string" || !/^#[0-9a-fA-F]{6}$/.test(val)) return;
      root.style.setProperty(`--${name}`, val);
      if (withRgb) {
        const rgb = hexToRgbTriplet(val);
        if (rgb) root.style.setProperty(`--${name}-rgb`, rgb);
      }
    };

    setHex("bg", theme.bg, true);
    setHex("panel", theme.panel, false);
    setHex("panel2", theme.panel2, false);
    setHex("surface", theme.surface, true);
    setHex("fg", theme.fg, true);
    setHex("mute", theme.mute, false);
    setHex("dim", theme.dim, false);
    setHex("o1", theme.o1, true);
    setHex("o2", theme.o2, true);
    setHex("o3", theme.o3, true);
    setHex("on-accent", theme.on_accent, false);
    setHex("ok", theme.ok, true);
    setHex("warn", theme.warn, true);
    setHex("danger", theme.danger, true);
    setHex("plan", theme.plan, true);

    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta && theme.bg) meta.setAttribute("content", theme.bg);

    const tag = document.getElementById("themeTag");
    if (tag && theme.name) {
      tag.textContent = theme.name.replace(/-/g, " ");
    }
  }

  function showAuthGate(msg) {
    const gate = document.getElementById("authGate");
    const errEl = document.getElementById("authError");
    if (gate) gate.classList.remove("hidden");
    if (errEl) errEl.textContent = msg || "";
    const inp = document.getElementById("authPinInput");
    if (inp) setTimeout(() => inp.focus(), 50);
  }

  function hideAuthGate() {
    const gate = document.getElementById("authGate");
    const errEl = document.getElementById("authError");
    if (gate) gate.classList.add("hidden");
    if (errEl) errEl.textContent = "";
  }

  async function refreshOverview(fromBackground) {
    try {
      const data = await api("GET", "/api/overview");
      hideAuthGate();
      state.overview = data;
      if (data.theme) applyTheme(data.theme);
      const owner = data.setup && data.setup.owner;
      document.getElementById("actorLabel").textContent = owner
        ? `${owner.display_name} · Owner`
        : (data.actor || "Guardian");

      const kids = data.children || [];
      if (kids.length > 0 && !kids.some((k) => k.status.child.username === state.selectedKid)) {
        state.selectedKid = kids[0].status.child.username;
      }

      const badge = document.getElementById("reqBadge");
      const count = (data.pending_requests || []).length;
      badge.textContent = String(count);
      badge.classList.toggle("hidden", count === 0);

      const prog = setupProgress(data.setup);
      document.getElementById("setupDot").classList.toggle("hidden", prog.allDone);

      if (!fromBackground || !isEditingForm()) {
        renderCurrentTab();
      }
      if (!state.sseConnected) {
        connectSse();
      }
    } catch (err) {
      if (err && err.authRequired) {
        showAuthGate("");
        return;
      }
      showToast(err.message);
    }
  }

  async function loadReport(username) {
    if (!username) return;
    try {
      const data = await api("GET", `/api/kids/${encodeURIComponent(username)}/report?days=7`);
      state.reportCache[username] = data;
      if (state.tab === "activity") renderActivity();
    } catch (err) {
      showToast(err.message);
    }
  }

  async function loadInstalledApps(force) {
    if (state.loadingApps) return;
    if (state.installedApps !== null && !force) return;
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

  function setTab(tab) {
    state.tab = tab;
    const titles = {
      overview: ["Family Overview", "Tailscale Parent Console"],
      requests: ["Pending Requests", "1-Tap Time Approvals"],
      rules: ["Schedules, Apps & Web", "Per-Child Policy Engine"],
      activity: ["Activity & Reports", "7-Day Usage & Audit Trail"],
      settings: ["Setup & Settings", "Tailscale, Accounts & Alerts"],
    };
    const pair = titles[tab] || ["Vesper", "Guardian Console"];
    document.getElementById("pageTitle").textContent = pair[0];
    document.getElementById("topSub").textContent = pair[1];
    document.querySelectorAll(".nav-btn").forEach((b) => {
      b.classList.toggle("active", b.dataset.tab === tab);
    });
    document.querySelectorAll(".tab-panel").forEach((p) => {
      p.classList.toggle("active", p.id === `tab-${tab}`);
    });
    if (tab === "activity" && state.selectedKid) {
      loadReport(state.selectedKid);
    }
    if (tab === "rules" && state.installedApps === null) {
      loadInstalledApps(false);
    }
    renderCurrentTab();
  }

  function renderCurrentTab() {
    if (!state.overview) return;
    if (state.tab === "overview") renderOverview();
    else if (state.tab === "requests") renderRequests();
    else if (state.tab === "rules") renderRules();
    else if (state.tab === "activity") renderActivity();
    else if (state.tab === "settings") renderSettings();
  }

  function renderSetupWizardCard(compact) {
    const setup = state.overview.setup || { tailscale: {}, candidate_accounts: [] };
    const ts = setup.tailscale || {};
    const owner = setup.owner || null;
    const prog = setupProgress(setup);
    const pwaUrl = ts.serve_url || window.location.origin;

    const ownerNameInput = el("input", {
      type: "text",
      placeholder: "Your name (e.g. Mom / Dad / Guardian)",
      value: owner ? owner.display_name : "",
    });

    const pinInput = el("input", {
      type: "text",
      class: "pin-mask",
      inputmode: "numeric",
      spellcheck: "false",
      autocapitalize: "off",
      autocorrect: "off",
      minlength: "4",
      maxlength: "32",
      placeholder: "Choose a 4–32 char Parent PIN",
      required: "true",
    });

    const uInput = el("input", { type: "text", placeholder: "Linux username (e.g. alex)", required: "true" });
    const dInput = el("input", { type: "text", placeholder: "Display name (e.g. Alex)" });
    const candidates = setup.candidate_accounts || [];

    return el("div", { class: prog.allDone ? "card" : "card hotp", style: "margin-bottom:16px;" },
      el("div", { class: "card-head" },
        el("div", null,
          makeEyebrow("Guardian Onboarding", `${prog.completed} of ${prog.total} ready`),
          el("div", { class: "kid-name" }, prog.allDone ? "Household Ready" : "Finish setting up Vesper"),
          el("div", { class: "kid-sub" }, prog.allDone
            ? "Primary guardian, Tailscale Serve, Parent PIN, and child accounts are configured."
            : "Claim ownership on your machine and finish these steps right from your Guardian Console.")
        ),
        makePill(prog.allDone ? "ok" : "warn", prog.allDone ? "Ready" : `${prog.completed}/${prog.total}`)
      ),
      el("div", { class: "progress-track" },
        el("div", { class: prog.allDone ? "progress-fill ok" : "progress-fill", style: `width:${Math.round((prog.completed / prog.total) * 100)}%` })
      ),
      el("div", { class: "setup-steps" },
        // Step 1: Primary Guardian / Owner
        (!compact || !prog.ownerDone)
          ? el("div", { class: prog.ownerDone ? "setup-step done" : "setup-step" },
              el("div", { class: "step-head" },
                el("div", { class: "step-title" },
                  el("span", { class: "step-num" }, prog.ownerDone ? "✓" : "1"),
                  "Primary Guardian (Owner)"
                ),
                makePill(prog.ownerDone ? "ok" : "warn", prog.ownerDone ? "Owner Set" : "Unclaimed")
              ),
              el("div", { class: "kid-sub" }, owner
                ? `${owner.display_name} (@${owner.username})${owner.tailscale_login ? ` · locked to ${owner.tailscale_login}` : ""}`
                : "Set yourself as the household owner. Locks this console to your Tailscale identity and prevents accidental self-lockout."),
              !prog.ownerDone
                ? el("form", {
                    class: "inline-form",
                    onSubmit: (e) => {
                      e.preventDefault();
                      claimOwner(ownerNameInput.value, !ts.serve_active && ts.installed);
                    },
                  },
                    ownerNameInput,
                    el("button", { class: "btn hot", type: "submit", disabled: state.busyTailscale },
                      state.busyTailscale ? "Claiming..." : "Claim Ownership")
                  )
                : null
            )
          : null,

        // Step 2: Tailscale Serve
        el("div", { class: prog.tsDone ? "setup-step done" : "setup-step" },
          el("div", { class: "step-head" },
            el("div", { class: "step-title" },
              el("span", { class: "step-num" }, prog.tsDone ? "✓" : "2"),
              "Tailscale Private HTTPS & Phone PWA"
            ),
            makePill(
              prog.tsDone ? "ok" : ts.running ? "warn" : "danger",
              prog.tsDone ? `Active :${ts.serve_port || 8443}` : ts.running ? "Not Exposed" : "Tailscale Offline"
            )
          ),
          el("div", { class: "kid-sub" }, ts.serve_active
            ? "Served strictly over root-only Unix socket on your Tailnet (zero open TCP ports)."
            : ts.running
              ? `Tailscale is connected (${ts.dns_name || "host"}). Click once to enable private HTTPS on :8443.`
              : "Install and sign into Tailscale on this machine, then click Enable."),
          ts.serve_active
            ? el("div", { class: "url-box" },
                el("span", { class: "url-text" }, pwaUrl),
                el("div", { class: "btn-row" },
                  el("button", { class: "btn sm", type: "button", onClick: () => copyText(pwaUrl, "PWA URL copied") }, "Copy URL"),
                  el("button", {
                    class: "btn sm",
                    type: "button",
                    onClick: () => { state.showPhoneGuide = !state.showPhoneGuide; renderCurrentTab(); },
                  }, state.showPhoneGuide ? "Hide Phone Tip" : "Install on Phone")
                )
              )
            : el("div", { class: "btn-row", style: "margin-top:10px;" },
                el("button", {
                  class: "btn hot",
                  type: "button",
                  disabled: state.busyTailscale || !ts.installed,
                  onClick: () => configureTailscale(8443, false),
                }, state.busyTailscale ? "Enabling Tailscale Serve..." : "1-Click Enable Tailscale Serve (:8443)")
              ),
          state.showPhoneGuide
            ? el("div", { class: "hint" },
                "On iPhone/Android (connected to Tailscale): open ",
                el("span", { class: "mono", style: "color:var(--fg);" }, pwaUrl),
                " in Safari/Chrome → Share / Menu → Add to Home Screen."
              )
            : null
        ),

        // Step 3: Parent PIN
        (!compact || !prog.pinDone)
          ? el("div", { class: prog.pinDone ? "setup-step done" : "setup-step" },
              el("div", { class: "step-head" },
                el("div", { class: "step-title" },
                  el("span", { class: "step-num" }, prog.pinDone ? "✓" : "3"),
                  "Parent Unlock PIN"
                ),
                makePill(prog.pinDone ? "ok" : "warn", prog.pinDone ? "Configured" : "Not Set")
              ),
              el("div", { class: "kid-sub" }, "Lets you type a quick PIN right on your child's screen for instant extra time (Argon2id hashed, 3-strikes protected)."),
              !prog.pinDone
                ? el("form", {
                    class: "inline-form",
                    onSubmit: async (e) => {
                      e.preventDefault();
                      const val = pinInput.value;
                      pinInput.value = "";
                      try {
                        await api("POST", "/api/settings/pin", { pin: val });
                        showToast("Parent PIN configured");
                        refreshOverview();
                      } catch (err) { showToast(err.message); }
                    },
                  },
                    pinInput,
                    el("button", { class: "btn hot", type: "submit" }, "Save PIN")
                  )
                : null
            )
          : null,

        // Step 4: Enroll First Child
        (!compact || !prog.kidDone)
          ? el("div", { class: prog.kidDone ? "setup-step done" : "setup-step" },
              el("div", { class: "step-head" },
                el("div", { class: "step-title" },
                  el("span", { class: "step-num" }, prog.kidDone ? "✓" : "4"),
                  "Enroll Child Linux Account"
                ),
                makePill(prog.kidDone ? "ok" : "warn", prog.kidDone ? `${setup.child_count} Enrolled` : "Action Needed")
              ),
              el("div", { class: "kid-sub" }, "Pick a starter preset, then click a detected non-admin Linux account (or enter a username below)."),
              el("div", { class: "btn-row", style: "margin-top:10px;" },
                ...SCHEDULE_PRESETS.map((p) =>
                  el("button", {
                    class: `btn chip${state.enrollPreset === p.id ? " selected" : ""}`,
                    type: "button",
                    onClick: () => { state.enrollPreset = p.id; renderCurrentTab(); },
                  }, p.label)
                )
              ),
              candidates.length > 0
                ? el("div", { class: "btn-row", style: "margin-top:10px;" },
                    ...candidates.map((c) =>
                      el("button", {
                        class: "btn hot sm",
                        type: "button",
                        onClick: () => enrollChildWithPreset(c.username, c.display_name, state.enrollPreset),
                      }, `+ 1-Click Enroll ${c.display_name} (@${c.username})`)
                    )
                  )
                : el("div", { style: "margin-top:10px;" },
                    el("div", { class: "hint" }, "No unenrolled non-admin Linux accounts detected yet. Create one in terminal, then click Refresh:"),
                    el("div", { class: "code-line" },
                      el("code", null, "sudo useradd -m alex && sudo passwd alex"),
                      el("button", {
                        class: "btn sm",
                        type: "button",
                        onClick: () => copyText("sudo useradd -m alex && sudo passwd alex", "Command copied"),
                      }, "Copy")
                    )
                  ),
              el("form", {
                class: "inline-form",
                style: "margin-top:10px;",
                onSubmit: async (e) => {
                  e.preventDefault();
                  const ok = await enrollChildWithPreset(uInput.value, dInput.value, state.enrollPreset);
                  if (ok) {
                    uInput.value = "";
                    dInput.value = "";
                  }
                },
              },
                uInput,
                dInput,
                el("button", { class: "btn", type: "submit" }, "Enroll")
              )
            )
          : null
      )
    );
  }

  function renderRequestCard(r, featured) {
    const resolve = async (approve, overrideMins) => {
      try {
        await api("POST", `/api/requests/${encodeURIComponent(r.id)}/resolve`, {
          approve,
          override_mins: overrideMins || null,
        });
        showToast(approve ? `Approved +${overrideMins || r.requested_mins}m for ${r.username}` : `Denied request for ${r.username}`);
        refreshOverview();
      } catch (e) { showToast(e.message); }
    };

    const subtitle = r.target ? `${r.kind.replace(/_/g, " ")} · ${r.target}` : r.kind.replace(/_/g, " ");
    return el("div", { class: featured ? "card hotp" : "card" },
      el("div", { class: "card-head" },
        el("div", null,
          el("div", { class: "kid-name" }, `${r.username} asked for +${r.requested_mins}m`),
          el("div", { class: "kid-sub mono" }, subtitle)
        ),
        makePill("warn", "Pending")
      ),
      r.note ? el("p", { style: "margin:0 0 14px;color:var(--fg);font-size:14px;" }, `“${r.note}”`) : null,
      el("div", { class: "btn-row" },
        el("button", { class: "btn hot", type: "button", onClick: () => resolve(true, r.requested_mins) }, `Approve +${r.requested_mins}m`),
        r.requested_mins !== 15 ? el("button", { class: "btn ok", type: "button", onClick: () => resolve(true, 15) }, "+15m") : null,
        r.requested_mins !== 30 ? el("button", { class: "btn ok", type: "button", onClick: () => resolve(true, 30) }, "+30m") : null,
        el("button", { class: "btn danger", type: "button", onClick: () => resolve(false) }, "Deny")
      )
    );
  }

  function renderOverview() {
    const root = document.getElementById("tab-overview");
    clear(root);

    const kids = state.overview.children || [];
    const reqs = state.overview.pending_requests || [];
    const setup = state.overview.setup || { tailscale: {} };
    const prog = setupProgress(setup);

    const activeCount = kids.filter((k) => k.status.online && !k.status.session_locked && k.status.access.allowed).length;

    // 4-tile KPI Strip
    root.appendChild(
      el("div", { class: "kpi-strip" },
        el("div", { class: "kpi" },
          el("div", { class: "caps", style: "color:var(--dim);" }, "Children"),
          el("div", { class: "kpi-val grad" }, String(kids.length))
        ),
        el("div", { class: "kpi" },
          el("div", { class: "caps", style: "color:var(--dim);" }, "Active Now"),
          el("div", { class: "kpi-val", style: activeCount > 0 ? "color:var(--ok);" : "" }, String(activeCount))
        ),
        el("div", {
          class: reqs.length > 0 ? "kpi hotp clickable" : "kpi clickable",
          onClick: () => setTab("requests"),
        },
          el("div", { class: "caps", style: "color:var(--dim);" }, "Requests"),
          el("div", { class: "kpi-val", style: reqs.length > 0 ? "color:var(--o1);" : "" }, String(reqs.length))
        ),
        el("div", {
          class: "kpi clickable",
          onClick: () => setTab("settings"),
        },
          el("div", { class: "caps", style: "color:var(--dim);" }, "Tailscale"),
          el("div", {
            class: "kpi-val mono",
            style: `font-size:16px;padding-top:4px;color:${setup.tailscale && setup.tailscale.serve_active ? "var(--ok)" : "var(--o1)"};`,
          }, setup.tailscale && setup.tailscale.serve_active ? `:${setup.tailscale.serve_port || 8443}` : "Setup")
        )
      )
    );

    // Inline 1-tap pending requests banner
    if (reqs.length > 0) {
      root.appendChild(makeEyebrow("Needs Attention", `${reqs.length} pending`));
      for (const r of reqs) {
        root.appendChild(renderRequestCard(r, true));
      }
      root.appendChild(el("div", { style: "height:14px;" }));
    }

    // Guided setup wizard if anything isn't configured yet
    if (!prog.allDone) {
      root.appendChild(renderSetupWizardCard(true));
    }

    if (kids.length === 0) {
      return;
    }

    const anyLocked = kids.some((k) => k.status && k.status.access && k.status.access.lock_reason === "manual_lock");
    const allHoliday = kids.length > 0 && kids.every((k) => k.status && k.status.holiday_today);
    const doFamilyPause = async (minutes, reason) => {
      try {
        await api("POST", "/api/family/pause", { minutes, reason });
        showToast(reason ? `Paused all kids (${reason})` : minutes ? `Paused all kids for ${minutes}m` : "Paused all kids");
        refreshOverview();
      } catch (e) { showToast(e.message); }
    };
    const doFamilyResume = async () => {
      try {
        await api("POST", "/api/family/resume", {});
        showToast("Resumed all paused kids");
        refreshOverview();
      } catch (e) { showToast(e.message); }
    };
    const doFamilyHoliday = async () => {
      try {
        const next = !allHoliday;
        await api("POST", "/api/family/holiday", { enabled: next });
        showToast(next ? "No School Today enabled (weekend schedule)" : "Returned to regular weekday schedule");
        refreshOverview();
      } catch (e) { showToast(e.message); }
    };

    root.appendChild(
      el("div", { class: "card-head", style: "margin-bottom:10px;" },
        makeEyebrow("Household", `${kids.length} enrolled`),
        el("div", { class: "btn-row", style: "gap:6px;" },
          el("button", {
            class: allHoliday ? "btn ok sm" : "btn sm",
            type: "button",
            title: "Use weekend schedule for today only without editing saved weekday rules",
            onClick: doFamilyHoliday,
          }, allHoliday ? "No School: ON" : "No School Today"),
          el("button", { class: "btn sm", type: "button", onClick: () => doFamilyPause(30, "Break") }, "Pause 30m"),
          el("button", { class: "btn sm", type: "button", onClick: () => doFamilyPause(60, "Dinner") }, "Dinner (1h)"),
          el("button", { class: "btn danger sm", type: "button", onClick: () => doFamilyPause(null, "Family Time") }, "Pause All"),
          anyLocked
            ? el("button", { class: "btn hot sm", type: "button", onClick: doFamilyResume }, "Resume All")
            : null
        )
      )
    );
    const rewardPresets = (state.overview.setup && state.overview.setup.reward_presets) || [];
    const grid = el("div", { class: "grid" });
    for (const item of kids) {
      const st = item.status;
      const child = st.child;
      const access = st.access;
      const wp = item.web_policy || {};

      let pillKind = "";
      let pillText = "Offline";
      if (!access.allowed) {
        pillKind = "danger";
        pillText = access.lock_reason === "outside_allowed_hours" ? "Downtime"
          : access.lock_reason === "manual_lock" ? "Locked" : "Time's Up";
      } else if (st.online) {
        pillKind = access.warning_level !== "none" ? "warn" : "ok";
        pillText = st.session_locked ? "Screen Locked" : st.idle ? "Idle" : "Active";
      }

      const limit = access.daily_limit_secs || 0;
      const totalBudget = limit + (access.bonus_secs_today || 0);
      const pct = totalBudget > 0 ? Math.min(100, Math.round((access.active_secs_today / totalBudget) * 100)) : 0;
      const fillClass = !access.allowed ? "progress-fill danger"
        : access.warning_level !== "none" ? "progress-fill warn" : "progress-fill";

      const topApps = (st.app_usage_today || []).slice(0, 3);
      const appsBlock = topApps.length > 0
        ? el("div", { style: "margin-bottom: 14px;" },
            ...topApps.map((a) =>
              el("div", { class: "list-row" },
                el("span", { style: "font-size:13px;" }, a.app_label),
                el("span", { class: "mono", style: "font-size:12.5px;color:var(--mute);" }, fmtSecs(a.active_secs))
              )
            )
          )
        : null;

      const doGrant = async (mins, reasonText) => {
        try {
          const kind = !access.allowed && access.lock_reason === "outside_allowed_hours"
            ? "downtime_bypass" : "screen_time";
          await api("POST", `/api/kids/${encodeURIComponent(child.username)}/grant`, {
            minutes: mins,
            kind,
            reason: reasonText || "Granted from Parent PWA",
          });
          showToast(`Granted +${mins}m to ${child.display_name}${reasonText ? ` (${reasonText})` : ""}`);
          refreshOverview();
        } catch (e) { showToast(e.message); }
      };

      const focusMode = st.focus_mode && st.focus_mode.active ? st.focus_mode : null;
      const startFocus = async (mins) => {
        try {
          await api("POST", `/api/kids/${encodeURIComponent(child.username)}/focus`, {
            minutes: mins,
            pause_budget: state.focusPauseBudget !== false,
            reason: "Homework",
          });
          state.focusPickerKid = "";
          showToast(`Focus Mode active (${mins}m) for ${child.display_name}`);
          refreshOverview();
        } catch (e) { showToast(e.message); }
      };
      const endFocus = async () => {
        try {
          await api("POST", `/api/kids/${encodeURIComponent(child.username)}/focus`, {
            minutes: null,
            pause_budget: false,
          });
          showToast(`Ended Focus Mode for ${child.display_name}`);
          refreshOverview();
        } catch (e) { showToast(e.message); }
      };
      const doKidHolidayToggle = async () => {
        try {
          const next = !st.holiday_today;
          await api("POST", `/api/kids/${encodeURIComponent(child.username)}/holiday`, { enabled: next });
          showToast(next ? `${child.display_name}: using weekend schedule today` : `${child.display_name}: regular weekday schedule`);
          refreshOverview();
        } catch (e) { showToast(e.message); }
      };
      const focusPauseBox = makeCheckbox(state.focusPauseBudget !== false, "Pause daily play-budget burn during Focus");
      focusPauseBox.input.addEventListener("change", () => {
        state.focusPauseBudget = focusPauseBox.input.checked;
      });

      const doLockToggle = async () => {
        try {
          const endpoint = access.lock_reason === "manual_lock" ? "unlock" : "lock";
          await api("POST", `/api/kids/${encodeURIComponent(child.username)}/${endpoint}`, {});
          showToast(endpoint === "lock" ? `Locked ${child.display_name}` : `Unlocked ${child.display_name}`);
          refreshOverview();
        } catch (e) { showToast(e.message); }
      };

      const webLabel = wp.enabled ? (wp.dns_server || "Filtered") : "Off";
      const remoteInfo = state.overview.remote || {};
      const remoteHost = st.active_ssh_host || remoteInfo.tailscale_host || window.location.hostname || "localhost";
      const activeRemote = st.active_remote_session || null;
      const activeDeviceLabel = st.active_device_name ? ` · on ${st.active_device_name}` : "";

      grid.appendChild(
        el("div", { class: !access.allowed ? "card hotp" : "card" },
          el("div", { class: "card-head" },
            el("div", { class: "kid-id" },
              el("div", { class: "avatar" }, initials(child.display_name)),
              el("div", null,
                el("div", { class: "kid-name" }, child.display_name),
                el("div", { class: "kid-sub mono" }, `@${child.username} · uid ${child.uid}${activeDeviceLabel}`)
              )
            ),
            el("div", { class: "btn-row", style: "gap:6px;" },
              st.holiday_today ? makePill("ok", "No School") : null,
              focusMode ? makePill("plan", focusMode.reason ? `Focus: ${focusMode.reason}` : "Focus Mode") : null,
              activeRemote ? makePill("warn", `${activeRemote.guardian_name} viewing`) : null,
              makePill(pillKind, pillText)
            )
          ),
          el("div", { class: "stats-row" },
            el("div", { class: "stat" },
              el("div", { class: "stat-label" }, "Used"),
              el("div", { class: "stat-value" }, fmtSecs(access.active_secs_today))
            ),
            el("div", { class: "stat" },
              el("div", { class: "stat-label" }, "Remaining"),
              el("div", { class: "stat-value", style: access.allowed ? "color:var(--o1);" : "color:#ff7b89;" }, fmtSecs(access.remaining_secs))
            ),
            el("div", { class: "stat" },
              el("div", { class: "stat-label" }, "Web Filter"),
              el("div", { class: "stat-value mono", style: `font-size:13px;padding-top:2px;color:${wp.enabled ? "var(--ok)" : "var(--dim)"};` }, webLabel)
            )
          ),
          el("div", { class: "progress-track" },
            el("div", { class: fillClass, style: `width:${pct}%` })
          ),
          appsBlock,
          el("div", { class: "btn-row" },
            el("button", { class: "btn ok sm", type: "button", onClick: () => doGrant(15) }, "+15m"),
            el("button", { class: "btn ok sm", type: "button", onClick: () => doGrant(30) }, "+30m"),
            el("button", { class: "btn sm", type: "button", onClick: () => doGrant(60) }, "+1h"),
            ...rewardPresets.slice(0, 3).map((rp) =>
              el("button", {
                class: "btn chip sm",
                type: "button",
                title: `Grant +${rp.minutes}m (${rp.label})`,
                onClick: () => doGrant(rp.minutes, rp.label),
              }, `${rp.label} +${rp.minutes}m`)
            ),
            el("button", {
              class: focusMode ? "btn hot sm" : "btn sm",
              type: "button",
              title: focusMode ? "End Homework / Focus Mode" : "Pick Focus Mode duration to block games & chat",
              onClick: () => {
                if (focusMode) {
                  endFocus();
                } else {
                  state.focusPickerKid = state.focusPickerKid === child.username ? "" : child.username;
                  renderOverview();
                }
              },
            }, focusMode ? "End Focus" : "Focus…"),
            el("button", {
              class: st.holiday_today ? "btn ok sm" : "btn sm",
              type: "button",
              title: "Use weekend schedule for today only",
              onClick: doKidHolidayToggle,
            }, st.holiday_today ? "No School ✓" : "No School"),
            el("button", {
              class: access.lock_reason === "manual_lock" ? "btn hot sm" : "btn danger sm",
              type: "button",
              onClick: doLockToggle,
            }, access.lock_reason === "manual_lock" ? "Unlock" : "Lock Now"),
            st.remote_enabled
              ? el("button", {
                  class: activeRemote ? "btn hot sm" : "btn sm",
                  type: "button",
                  title: `Copy gliff ${child.username}@${remoteHost}`,
                  onClick: () => copyText(`gliff ${child.username}@${remoteHost}`, `Copied: gliff ${child.username}@${remoteHost}`),
                }, activeRemote ? "Viewing" : "Gliff Assist")
              : null,
            el("button", {
              class: "btn sm",
              style: "margin-left:auto;",
              type: "button",
              onClick: () => {
                state.selectedKid = child.username;
                setTab("rules");
              },
            }, "Rules →")
          ),
          !focusMode && state.focusPickerKid === child.username
            ? el("div", { style: "margin-top:10px;padding:10px;border:1px solid var(--line);border-radius:10px;background:rgba(255,255,255,0.02);" },
                el("div", { class: "kid-sub", style: "margin-bottom:8px;font-weight:500;" }, "Start Homework / Focus Mode (blocks games & chat):"),
                el("div", { class: "btn-row", style: "margin-bottom:8px;" },
                  el("button", { class: "btn hot sm", type: "button", onClick: () => startFocus(30) }, "30m"),
                  el("button", { class: "btn hot sm", type: "button", onClick: () => startFocus(45) }, "45m"),
                  el("button", { class: "btn hot sm", type: "button", onClick: () => startFocus(60) }, "1h"),
                  el("button", { class: "btn hot sm", type: "button", onClick: () => startFocus(120) }, "2h"),
                  el("button", {
                    class: "btn sm",
                    style: "margin-left:auto;",
                    type: "button",
                    onClick: () => { state.focusPickerKid = ""; renderOverview(); },
                  }, "Cancel")
                ),
                focusPauseBox.el
              )
            : null
        )
      );
    }
    root.appendChild(grid);
  }

  function renderRequests() {
    const root = document.getElementById("tab-requests");
    clear(root);
    const reqs = state.overview.pending_requests || [];
    if (reqs.length === 0) {
      root.appendChild(
        el("div", { class: "card" },
          makeEyebrow("Inbox", "All clear"),
          el("div", { class: "empty" }, "No pending screen-time or app unlock requests right now. New requests appear here instantly over SSE.")
        )
      );
      return;
    }

    root.appendChild(makeEyebrow("Pending Approvals", `${reqs.length} waiting`));
    for (const r of reqs) {
      root.appendChild(renderRequestCard(r, true));
    }
  }

  function renderKidPillBar(onSelect) {
    const kids = state.overview.children || [];
    return el("div", { class: "kid-tabs" },
      ...kids.map((k) => {
        const u = k.status.child.username;
        const active = u === state.selectedKid;
        return el("button", {
          class: `btn chip${active ? " selected" : ""}`,
          type: "button",
          onClick: () => {
            state.selectedKid = u;
            onSelect(u);
          },
        }, `${k.status.child.display_name} (@${u})`);
      })
    );
  }

  function renderRules() {
    const root = document.getElementById("tab-rules");
    clear(root);
    const kids = state.overview.children || [];
    if (kids.length === 0) {
      root.appendChild(
        el("div", { class: "card" },
          el("div", { class: "kid-name" }, "No child accounts enrolled"),
          el("div", { class: "empty" }, "Enroll a child in Setup first to configure schedules, game limits, and DNS filtering."),
          el("button", { class: "btn hot", type: "button", onClick: () => setTab("settings") }, "Go to Setup")
        )
      );
      return;
    }

    const current = kids.find((k) => k.status.child.username === state.selectedKid) || kids[0];
    state.selectedKid = current.status.child.username;

    root.appendChild(renderKidPillBar(() => renderRules()));

    // 1. Daily Schedule & Bedtime
    const wd = current.schedules.find((s) => (s.day_mask & 0b0011111) !== 0) || { daily_limit_mins: 120, allowed_windows: [] };
    const we = current.schedules.find((s) => (s.day_mask & 0b1100000) !== 0) || { daily_limit_mins: 180, allowed_windows: [] };
    const wdStartVal = wd.allowed_windows && wd.allowed_windows[0] ? wd.allowed_windows[0].start.slice(0, 5) : "07:00";
    const wdEndVal = wd.allowed_windows && wd.allowed_windows[0] ? wd.allowed_windows[0].end.slice(0, 5) : "20:30";
    const weStartVal = we.allowed_windows && we.allowed_windows[0] ? we.allowed_windows[0].start.slice(0, 5) : "07:30";
    const weEndVal = we.allowed_windows && we.allowed_windows[0] ? we.allowed_windows[0].end.slice(0, 5) : "21:30";

    const wdMinsInput = el("input", { type: "number", min: "0", max: "1440", value: wd.daily_limit_mins ?? "", placeholder: "Unlimited" });
    const weMinsInput = el("input", { type: "number", min: "0", max: "1440", value: we.daily_limit_mins ?? "", placeholder: "Unlimited" });
    const wdStartInput = el("input", { type: "time", value: wdStartVal });
    const wdEndInput = el("input", { type: "time", value: wdEndVal });
    const weStartInput = el("input", { type: "time", value: weStartVal });
    const weEndInput = el("input", { type: "time", value: weEndVal });
    const limitHoursToggle = makeCheckbox(
      (wd.allowed_windows && wd.allowed_windows.length > 0) || (we.allowed_windows && we.allowed_windows.length > 0),
      "Enforce allowed hours / bedtime window"
    );

    const buildWindow = (s, e) => {
      if (!limitHoursToggle.input.checked || !s || !e || s === e) return [];
      return [{ start: `${s}:00`, end: `${e}:00` }];
    };

    const schedForm = el("form", {
      class: "card",
      onSubmit: async (e) => {
        e.preventDefault();
        try {
          const wdVal = wdMinsInput.value.trim() === "" ? null : Number(wdMinsInput.value);
          const weVal = weMinsInput.value.trim() === "" ? null : Number(weMinsInput.value);
          await api("PUT", `/api/kids/${encodeURIComponent(state.selectedKid)}/schedule`, {
            schedules: [
              { day_mask: 0b0011111, daily_limit_mins: wdVal, allowed_windows: buildWindow(wdStartInput.value, wdEndInput.value) },
              { day_mask: 0b1100000, daily_limit_mins: weVal, allowed_windows: buildWindow(weStartInput.value, weEndInput.value) },
            ],
          });
          showToast(`Schedule saved for ${current.status.child.display_name}`);
          refreshOverview();
        } catch (err) { showToast(err.message); }
      },
    },
      makeEyebrow("01", "Daily Schedule & Bedtime"),
      el("div", { class: "btn-row", style: "margin-bottom:12px;" },
        ...SCHEDULE_PRESETS.map((p) =>
          el("button", {
            class: "btn chip",
            type: "button",
            onClick: () => {
              wdMinsInput.value = p.wd === null ? "" : String(p.wd);
              weMinsInput.value = p.we === null ? "" : String(p.we);
              wdStartInput.value = p.wdStart;
              wdEndInput.value = p.wdEnd;
              weStartInput.value = p.weStart;
              weEndInput.value = p.weEnd;
              limitHoursToggle.input.checked = p.id !== "unlimited";
              showToast(`Preset "${p.label}" loaded — click Save Schedule`);
            },
          }, p.label)
        )
      ),
      el("div", { class: "form-grid two" },
        el("label", { class: "field" }, "Weekday daily budget (minutes, blank = unlimited)", wdMinsInput),
        el("label", { class: "field" }, "Weekend daily budget (minutes, blank = unlimited)", weMinsInput),
        el("div", { class: "field" },
          el("span", { style: "font-size:12px;color:var(--mute);" }, "Weekday allowed hours"),
          el("div", { class: "time-range" }, wdStartInput, el("span", { class: "time-sep" }, "to"), wdEndInput)
        ),
        el("div", { class: "field" },
          el("span", { style: "font-size:12px;color:var(--mute);" }, "Weekend allowed hours"),
          el("div", { class: "time-range" }, weStartInput, el("span", { class: "time-sep" }, "to"), weEndInput)
        )
      ),
      el("div", { style: "margin-top:12px;" }, limitHoursToggle.row),
      el("div", { class: "btn-row", style: "margin-top:14px;" },
        el("button", { class: "btn hot", type: "submit" }, "Save Schedule")
      )
    );

    // 2. Apps & Games Rules
    const labelInput = el("input", { type: "text", placeholder: "e.g. Stardew Valley or All Games", required: "true" });
    const matchTypeSel = el("select", null,
      el("option", { value: "category" }, "Category (games, browsers, chat, terminals)"),
      el("option", { value: "steam_app_id" }, "Steam AppID"),
      el("option", { value: "flatpak" }, "Flatpak App ID"),
      el("option", { value: "binary" }, "Binary Name"),
      el("option", { value: "desktop_id" }, "Desktop ID")
    );
    const matchValInput = el("input", { type: "text", placeholder: "e.g. games", required: "true" });
    const actionSel = el("select", null,
      el("option", { value: "limit" }, "Daily Limit"),
      el("option", { value: "block" }, "Block"),
      el("option", { value: "allow" }, "Always Allow (Exception)")
    );
    const limitInput = el("input", { type: "number", min: "1", max: "1440", value: "60" });
    const limitWrap = el("label", { class: "field" }, "Daily limit (minutes)", limitInput);

    const placeholders = {
      category: "games, browsers, chat, or terminals",
      steam_app_id: "e.g. 413150 (Stardew Valley)",
      flatpak: "e.g. com.discordapp.Discord",
      binary: "e.g. firefox",
      desktop_id: "e.g. org.prismlauncher.PrismLauncher",
    };
    matchTypeSel.addEventListener("change", () => {
      matchValInput.placeholder = placeholders[matchTypeSel.value] || "match value";
    });
    actionSel.addEventListener("change", () => {
      limitWrap.classList.toggle("hidden", actionSel.value !== "limit");
    });

    const addQuickRule = async (qr) => {
      try {
        await api("POST", `/api/kids/${encodeURIComponent(state.selectedKid)}/apps`, {
          label: qr.ruleLabel,
          match_type: qr.match_type,
          match_value: qr.match_value,
          action: qr.action,
          daily_limit_mins: qr.daily_limit_mins,
        });
        showToast(`Added "${qr.ruleLabel}"`);
        refreshOverview();
      } catch (err) { showToast(err.message); }
    };

    const addRuleDirect = async (label, match_type, match_value, action, daily_limit_mins) => {
      try {
        await api("POST", `/api/kids/${encodeURIComponent(state.selectedKid)}/apps`, {
          label,
          match_type,
          match_value,
          action,
          daily_limit_mins,
        });
        showToast(`${action === "block" ? "Blocked" : action === "allow" ? "Allowed" : `Limited ${daily_limit_mins}m/d:`} ${label}`);
        refreshOverview();
      } catch (err) { showToast(err.message); }
    };

    const pickerListEl = el("div", { class: "app-picker-list" });
    const renderPickerRows = () => {
      clear(pickerListEl);
      if (state.loadingApps && state.installedApps === null) {
        pickerListEl.appendChild(el("div", { class: "empty" }, "Scanning installed Steam games, Flatpaks, and desktop apps..."));
        return;
      }
      const all = state.installedApps || [];
      const q = state.appSearch.trim().toLowerCase();
      const filtered = all.filter((a) => {
        if (state.appFilterSource !== "all" && a.source !== state.appFilterSource) return false;
        if (!q) return true;
        return a.label.toLowerCase().includes(q)
          || a.match_value.toLowerCase().includes(q)
          || (a.category || "").toLowerCase().includes(q)
          || (a.device_name || "").toLowerCase().includes(q);
      });
      if (filtered.length === 0) {
        pickerListEl.appendChild(el("div", { class: "empty" }, "No matching installed apps or games found."));
        return;
      }
      for (const app of filtered.slice(0, 45)) {
        pickerListEl.appendChild(
          el("div", { class: "list-row" },
            el("div", { style: "min-width:0;" },
              el("div", { style: "font-weight:500;font-size:13.5px;" }, app.label),
              el("div", { class: "kid-sub mono" }, `${app.source} · ${app.match_value}${app.category ? ` · ${app.category}` : ""}${app.device_name ? ` · on ${app.device_name}` : ""}`)
            ),
            el("div", { class: "btn-row" },
              el("button", { class: "btn sm", type: "button", onClick: () => addRuleDirect(app.label, app.match_type, app.match_value, "limit", 30) }, "30m/d"),
              el("button", { class: "btn sm", type: "button", onClick: () => addRuleDirect(app.label, app.match_type, app.match_value, "limit", 60) }, "1h/d"),
              el("button", { class: "btn ok sm", type: "button", onClick: () => addRuleDirect(app.label, app.match_type, app.match_value, "allow", null) }, "Allow"),
              el("button", { class: "btn danger sm", type: "button", onClick: () => addRuleDirect(app.label, app.match_type, app.match_value, "block", null) }, "Block")
            )
          )
        );
      }
    };

    const discovered = state.installedApps || [];
    const counts = {
      all: discovered.length,
      steam: discovered.filter((a) => a.source === "steam").length,
      flatpak: discovered.filter((a) => a.source === "flatpak").length,
      desktop: discovered.filter((a) => a.source === "desktop").length,
    };

    const pickerSearchInput = el("input", {
      type: "text",
      value: state.appSearch,
      placeholder: "Search installed Steam games, Flatpaks, and apps...",
    });
    pickerSearchInput.addEventListener("input", () => {
      state.appSearch = pickerSearchInput.value;
      renderPickerRows();
    });

    if (state.showAppPicker) {
      renderPickerRows();
    }

    const appsCard = el("div", { class: "card" },
      makeEyebrow("02", "Apps, Steam & Flatpak Rules"),
      el("div", { class: "btn-row", style: "margin-bottom:12px;" },
        ...QUICK_APP_RULES.map((qr) =>
          el("button", { class: "btn chip", type: "button", onClick: () => addQuickRule(qr) }, `+ ${qr.label}`)
        ),
        el("button", {
          class: `btn chip${state.showAppPicker ? " selected" : ""}`,
          type: "button",
          onClick: () => {
            state.showAppPicker = !state.showAppPicker;
            if (state.showAppPicker && state.installedApps === null) {
              loadInstalledApps(false);
            } else {
              renderRules();
            }
          },
        }, state.showAppPicker ? "Hide Installed Apps" : `Browse Installed Apps (${counts.all})`)
      ),
      state.showAppPicker
        ? el("div", { class: "app-picker-box" },
            el("div", { class: "btn-row", style: "margin-bottom:10px;" },
              ...[["all", "All"], ["steam", "Steam"], ["flatpak", "Flatpak"], ["desktop", "Desktop"]].map(([k, lbl]) =>
                el("button", {
                  class: `btn chip${state.appFilterSource === k ? " selected" : ""}`,
                  type: "button",
                  onClick: () => { state.appFilterSource = k; renderRules(); },
                }, `${lbl} (${counts[k]})`)
              ),
              el("button", {
                class: "btn sm",
                style: "margin-left:auto;",
                type: "button",
                onClick: () => loadInstalledApps(true),
              }, "Rescan")
            ),
            pickerSearchInput,
            pickerListEl
          )
        : null,
      ...(current.app_rules.length === 0
        ? [el("div", { class: "empty" }, "No app rules yet. Click a quick preset above or add a custom Steam/Flatpak rule below.")]
        : current.app_rules.map((r) =>
            el("div", { class: "list-row" },
              el("div", null,
                el("div", { style: "font-weight:500;" }, r.label),
                el("div", { class: "kid-sub mono" }, `${r.action.toUpperCase()} · ${r.match_type}:${r.match_value}${r.daily_limit_mins ? ` · ${r.daily_limit_mins}m/day` : ""}`)
              ),
              el("button", {
                class: "btn danger sm",
                type: "button",
                onClick: async () => {
                  try {
                    await api("DELETE", `/api/apps/${encodeURIComponent(r.id)}`);
                    showToast(`Removed ${r.label}`);
                    refreshOverview();
                  } catch (err) { showToast(err.message); }
                },
              }, "Remove")
            )
          )),
      el("form", {
        style: "margin-top:14px;border-top:1px solid var(--line);padding-top:14px;",
        onSubmit: async (e) => {
          e.preventDefault();
          try {
            await api("POST", `/api/kids/${encodeURIComponent(state.selectedKid)}/apps`, {
              label: labelInput.value.trim(),
              match_type: matchTypeSel.value,
              match_value: matchValInput.value.trim(),
              action: actionSel.value,
              daily_limit_mins: actionSel.value === "limit" ? Number(limitInput.value) : null,
            });
            showToast("App rule added");
            refreshOverview();
          } catch (err) { showToast(err.message); }
        },
      },
        el("div", { class: "form-grid two" },
          el("label", { class: "field" }, "Rule label", labelInput),
          el("label", { class: "field" }, "Match type", matchTypeSel),
          el("label", { class: "field" }, "Match value", matchValInput),
          el("label", { class: "field" }, "Action", actionSel),
          limitWrap
        ),
        el("div", { class: "btn-row", style: "margin-top:14px;" },
          el("button", { class: "btn hot", type: "submit" }, "Add App Rule")
        )
      )
    );

    // 3. Web & DNS Filtering
    const wp = current.web_policy || {
      enabled: false,
      dns_server: "",
      block_doh_dot: true,
      apply_browser_policies: false,
      force_safe_search: true,
      disable_incognito: true,
      disable_devtools: false,
      blocked_domains: [],
      allowed_domains: [],
    };
    const wfEnabled = makeCheckbox(wp.enabled === true, "Enable per-UID nftables DNS filtering");
    const wfDns = el("input", { type: "text", value: wp.dns_server || "", placeholder: "e.g. 1.1.1.3 or local AdGuard IP" });
    const wfDoh = makeCheckbox(wp.block_doh_dot !== false, "Block encrypted DNS bypass (DoT port 853 & browser DoH)");
    const wfBrowser = makeCheckbox(wp.apply_browser_policies === true, "Apply Chromium / Brave / Firefox managed policies (SafeSearch, No Incognito, Blocked Sites)");
    const wfSafe = makeCheckbox(wp.force_safe_search !== false, "Force SafeSearch & YouTube Restricted Mode");
    const wfIncog = makeCheckbox(wp.disable_incognito !== false, "Disable Incognito / Private windows");
    const wfBlocked = el("input", {
      type: "text",
      value: (wp.blocked_domains || []).join(", "),
      placeholder: "tiktok.com, instagram.com",
    });

    const parseDomainCsv = (raw) =>
      Array.from(new Set(raw.split(/[\s,]+/).map((s) => s.trim().toLowerCase()).filter(Boolean)));

    const providerGrid = el("div", { class: "provider-grid" });
    const renderProviders = () => {
      clear(providerGrid);
      const val = wfDns.value.trim();
      for (const p of DNS_PROVIDERS) {
        const isSel = p.ip ? val === p.ip : (val !== "" && !DNS_PROVIDERS.some((x) => x.ip === val));
        providerGrid.appendChild(
          el("button", {
            class: `provider-btn${isSel ? " selected" : ""}`,
            type: "button",
            onClick: () => {
              if (p.ip) {
                wfDns.value = p.ip;
                wfEnabled.input.checked = true;
              } else {
                wfDns.focus();
              }
              renderProviders();
            },
          },
            el("div", { class: "provider-title" }, p.label),
            el("div", { class: "provider-sub" }, p.sub)
          )
        );
      }
    };
    renderProviders();
    wfDns.addEventListener("input", renderProviders);

    const webCard = el("form", {
      class: "card",
      onSubmit: async (e) => {
        e.preventDefault();
        try {
          await api("PUT", `/api/kids/${encodeURIComponent(state.selectedKid)}/web-filter`, {
            enabled: wfEnabled.input.checked,
            dns_server: wfDns.value.trim() || null,
            block_doh_dot: wfDoh.input.checked,
            apply_browser_policies: wfBrowser.input.checked,
            force_safe_search: wfSafe.input.checked,
            disable_incognito: wfIncog.input.checked,
            disable_devtools: false,
            blocked_domains: parseDomainCsv(wfBlocked.value),
            allowed_domains: wp.allowed_domains || [],
          });
          showToast("Web & DNS policy saved");
          refreshOverview();
        } catch (err) { showToast(err.message); }
      },
    },
      makeEyebrow("03", "Web & DNS Filtering"),
      el("div", { class: "kid-sub", style: "margin-bottom:12px;" }, "Scoped strictly to this child's Linux UID via isolated nftables table (never affects parent accounts)."),
      el("div", { class: "form-grid" },
        wfEnabled.row,
        providerGrid,
        el("label", { class: "field" }, "Filtered DNS server IP", wfDns),
        wfDoh.row,
        wfBrowser.row,
        wfSafe.row,
        wfIncog.row,
        el("label", { class: "field" }, "Blocked domains (comma-separated)", wfBlocked),
        el("div", { class: "btn-row" },
          ...DOMAIN_BUNDLES.map((b) =>
            el("button", {
              class: "btn chip",
              type: "button",
              onClick: () => {
                const merged = Array.from(new Set([...parseDomainCsv(wfBlocked.value), ...b.domains]));
                wfBlocked.value = merged.join(", ");
                wfBrowser.input.checked = true;
              },
            }, b.label)
          )
        )
      ),
      el("div", { class: "btn-row", style: "margin-top:14px;" },
        el("button", { class: "btn hot", type: "submit" }, "Save Web Filter")
      )
    );

    root.appendChild(schedForm);
    root.appendChild(appsCard);
    root.appendChild(webCard);
  }

  function renderActivity() {
    const root = document.getElementById("tab-activity");
    clear(root);
    const kids = state.overview.children || [];
    if (kids.length === 0) {
      root.appendChild(el("div", { class: "card" }, el("div", { class: "empty" }, "Enroll a child in Setup to view 7-day activity reports.")));
      return;
    }

    root.appendChild(renderKidPillBar((u) => loadReport(u)));

    const repData = state.reportCache[state.selectedKid];
    const chartCard = el("div", { class: "card" },
      el("div", { class: "card-head" },
        makeEyebrow("Screen Time", "Last 7 Days"),
        el("a", {
          class: "btn sm",
          href: `/api/kids/${encodeURIComponent(state.selectedKid)}/report.csv?days=7`,
          download: `vesper-${state.selectedKid}-7d.csv`,
          style: "text-decoration:none;",
        }, "Export CSV")
      )
    );

    if (!repData) {
      chartCard.appendChild(el("div", { class: "empty" }, "Loading activity report..."));
    } else {
      const days = repData.report.days || [];
      const totalSecs = repData.report.total_active_secs || 0;
      const avgSecs = days.length > 0 ? Math.round(totalSecs / days.length) : 0;

      chartCard.appendChild(
        el("div", { class: "stats-row", style: "grid-template-columns:repeat(2,minmax(0,1fr));" },
          el("div", { class: "stat" },
            el("div", { class: "stat-label" }, "7-Day Total"),
            el("div", { class: "stat-value grad" }, fmtSecs(totalSecs))
          ),
          el("div", { class: "stat" },
            el("div", { class: "stat-label" }, "Daily Average"),
            el("div", { class: "stat-value" }, fmtSecs(avgSecs))
          )
        )
      );

      const maxSecs = Math.max(60, ...days.map((d) => d.active_secs));
      const chart = el("div", { class: "bar-chart" });
      for (const d of days) {
        const pct = Math.max(5, Math.round((d.active_secs / maxSecs) * 100));
        chart.appendChild(
          el("div", { class: "bar-col" },
            el("div", { class: "bar-val" }, fmtSecs(d.active_secs)),
            el("div", { class: "bar-fill", style: `height:${pct}%` }),
            el("div", { class: "bar-label" }, d.date.slice(5))
          )
        );
      }
      chartCard.appendChild(chart);

      const appRows = repData.app_usage || [];
      if (appRows.length > 0) {
        chartCard.appendChild(el("div", { style: "margin-top:20px;" }, makeEyebrow("Apps & Games", "1-Click Rules")));
        for (const a of appRows.slice(0, 12)) {
          const quickRuleFromApp = async (action, mins) => {
            let match_type = "binary";
            let match_value = a.app_key;
            if (a.app_key.startsWith("steam:")) { match_type = "steam_app_id"; match_value = a.app_key.slice(6); }
            else if (a.app_key.startsWith("flatpak:")) { match_type = "flatpak"; match_value = a.app_key.slice(8); }
            else if (a.app_key.startsWith("desktop:")) { match_type = "desktop_id"; match_value = a.app_key.slice(8); }
            else if (a.app_key.startsWith("bin:")) { match_type = "binary"; match_value = a.app_key.slice(4); }
            try {
              await api("POST", `/api/kids/${encodeURIComponent(state.selectedKid)}/apps`, {
                label: a.app_label,
                match_type,
                match_value,
                action,
                daily_limit_mins: mins || null,
              });
              showToast(`${action === "block" ? "Blocked" : `Limited ${mins}m/d:`} ${a.app_label}`);
              refreshOverview();
            } catch (err) { showToast(err.message); }
          };

          chartCard.appendChild(
            el("div", { class: "list-row" },
              el("div", null,
                el("div", { style: "font-weight:500;font-size:13.5px;" }, a.app_label),
                el("div", { class: "kid-sub mono" }, `${a.date} · ${fmtSecs(a.active_secs)}${a.blocked_attempts > 0 ? ` · ${a.blocked_attempts} blocked` : ""}`)
              ),
              el("div", { class: "btn-row" },
                el("button", { class: "btn sm", type: "button", onClick: () => quickRuleFromApp("limit", 30) }, "30m/d"),
                el("button", { class: "btn danger sm", type: "button", onClick: () => quickRuleFromApp("block", null) }, "Block")
              )
            )
          );
        }
      }
    }
    root.appendChild(chartCard);

    const audit = state.overview.audit || [];
    const auditCard = el("div", { class: "card" },
      makeEyebrow("Audit Trail", "Recent Security & Policy Events"),
      ...(audit.length === 0
        ? [el("div", { class: "empty" }, "No audit events yet.")]
        : audit.slice(0, 15).map((e) =>
            el("div", { class: "list-row" },
              el("div", null,
                el("div", { style: "font-size:13px;font-weight:500;" }, `${e.action} · ${e.actor}`),
                el("div", { class: "kid-sub" }, e.details)
              ),
              makePill(e.severity === "severe" ? "danger" : e.severity === "warn" ? "warn" : "", e.severity)
            )
          ))
    );
    root.appendChild(auditCard);
  }

  function renderSettings() {
    const root = document.getElementById("tab-settings");
    clear(root);

    const setup = state.overview.setup || { tailscale: {}, candidate_accounts: [] };
    const ts = setup.tailscale || {};
    const owner = setup.owner || null;
    const kids = state.overview.children || [];

    // 0. Primary Guardian / Owner Card
    const ownerEditInput = el("input", {
      type: "text",
      placeholder: "Guardian display name",
      value: owner ? owner.display_name : "",
    });
    root.appendChild(
      el("form", {
        class: owner ? "card" : "card hotp",
        onSubmit: (e) => {
          e.preventDefault();
          claimOwner(ownerEditInput.value, false);
        },
      },
        el("div", { class: "card-head" },
          el("div", null,
            makeEyebrow("Ownership", "Primary Guardian"),
            el("div", { class: "kid-name" }, owner ? owner.display_name : "Unclaimed Household"),
            el("div", { class: "kid-sub mono" }, owner
              ? `@${owner.username}${owner.tailscale_login ? ` · ${owner.tailscale_login}` : ""}`
              : "Claim ownership to bind this machine and Tailscale console to your guardian account.")
          ),
          makePill(owner ? "ok" : "warn", owner ? "Owner" : "Unclaimed")
        ),
        el("div", { class: "inline-form" },
          ownerEditInput,
          el("button", { class: owner ? "btn" : "btn hot", type: "submit", disabled: state.busyTailscale },
            owner ? "Update Owner Name" : "Claim Ownership")
        )
      )
    );

    // 1. Local Desktop & Home Wi-Fi (LAN) Access Card
    const webAccess = setup.web_access || { local_port: 8480, local_url: "http://127.0.0.1:8480", lan_enabled: false, lan_urls: [], ufw_active: false };
    const lanPortInput = el("input", {
      type: "number",
      min: "1024",
      max: "65535",
      value: String(webAccess.local_port || 8480),
      style: "max-width:120px;",
    });
    const ufwCmd = `sudo ufw allow ${webAccess.local_port || 8480}/tcp`;
    root.appendChild(
      el("div", { class: "card" },
        el("div", { class: "card-head" },
          el("div", null,
            makeEyebrow("Local & Home Wi-Fi", "Works Without Tailscale"),
            el("div", { class: "kid-name" }, "Local & LAN Guardian Console"),
            el("div", { class: "kid-sub" }, "Always available locally on this machine via one-time admin tickets. Enable Home Wi-Fi (LAN) to open the console from your phone on local Wi-Fi using your Parent PIN (6+ characters recommended).")
          ),
          makePill(webAccess.lan_enabled ? "ok" : "", webAccess.lan_enabled ? "LAN Active" : "Local Only")
        ),
        el("div", { class: "url-box" },
          el("span", { class: "url-text" }, webAccess.local_url || "http://127.0.0.1:8480"),
          el("button", { class: "btn sm", type: "button", onClick: () => copyText(webAccess.local_url || "http://127.0.0.1:8480", "Local URL copied") }, "Copy Local")
        ),
        ...(webAccess.lan_enabled && (webAccess.lan_urls || []).length > 0
          ? webAccess.lan_urls.map((u) =>
              el("div", { class: "url-box", style: "margin-top:8px;" },
                el("span", { class: "url-text" }, u),
                el("button", { class: "btn sm", type: "button", onClick: () => copyText(u, "LAN URL copied") }, "Copy LAN URL")
              )
            )
          : []),
        webAccess.lan_enabled && webAccess.ufw_active
          ? el("div", { class: "code-line", style: "margin-top:8px;" },
              el("code", null, ufwCmd),
              el("button", { class: "btn sm", type: "button", onClick: () => copyText(ufwCmd, "Firewall command copied") }, "Copy ufw")
            )
          : null,
        el("div", { class: "btn-row", style: "margin-top:12px;" },
          lanPortInput,
          el("button", {
            class: webAccess.lan_enabled ? "btn danger" : "btn hot",
            type: "button",
            onClick: async () => {
              try {
                await api("POST", "/api/setup/lan", {
                  enabled: !webAccess.lan_enabled,
                  port: Number(lanPortInput.value) || 8480,
                });
                showToast(!webAccess.lan_enabled ? "Home Wi-Fi (LAN) console enabled" : "LAN disabled (loopback only)");
                refreshOverview();
              } catch (err) { showToast(err.message); }
            },
          }, webAccess.lan_enabled ? "Disable LAN (Local Only)" : "Enable Home Wi-Fi (LAN)"),
          state.overview.auth_mode === "cookie"
            ? el("button", {
                class: "btn",
                style: "margin-left:auto;",
                type: "button",
                onClick: async () => {
                  try {
                    await api("POST", "/api/auth/logout", {});
                    showAuthGate("Signed out");
                  } catch (err) { showToast(err.message); }
                },
              }, "Sign Out")
            : null
        )
      )
    );

    // 1b. 1-Click Tailscale Remote Access Card
    const portInput = el("input", {
      type: "number",
      min: "443",
      max: "65535",
      value: String(ts.serve_port || 8443),
      style: "max-width:130px;",
    });
    const pwaUrl = ts.serve_url || (webAccess.lan_enabled && webAccess.lan_urls && webAccess.lan_urls[0]) || window.location.origin;

    root.appendChild(
      el("div", { class: "card" },
        el("div", { class: "card-head" },
          el("div", null,
            makeEyebrow("Access Anywhere (Optional)", "Tailscale Serve · Automatic HTTPS + SSO"),
            el("div", { class: "kid-name" }, "Tailscale Remote Console"),
            el("div", { class: "kid-sub mono" }, ts.dns_name
              ? `${ts.dns_name}${ts.login_name ? ` · ${ts.login_name}` : ""}`
              : "Optional: install Tailscale for zero open LAN ports, automatic HTTPS, and access away from home.")
          ),
          makePill(ts.serve_active ? "ok" : ts.running ? "warn" : "", ts.serve_active ? "Serve Active" : ts.running ? "Ready" : "Optional")
        ),
        ts.serve_active
          ? el("div", { class: "url-box" },
              el("span", { class: "url-text" }, pwaUrl),
              el("button", { class: "btn sm", type: "button", onClick: () => copyText(pwaUrl, "PWA URL copied") }, "Copy URL")
            )
          : null,
        el("div", { class: "btn-row", style: "margin-top:12px;" },
          portInput,
          el("button", {
            class: "btn hot",
            type: "button",
            disabled: state.busyTailscale || !ts.installed,
            onClick: () => configureTailscale(portInput.value, false),
          }, state.busyTailscale ? "Applying..." : ts.serve_active ? "Update Tailscale Port" : "1-Click Enable Tailscale Serve"),
          ts.serve_active
            ? el("button", {
                class: "btn danger",
                type: "button",
                disabled: state.busyTailscale,
                onClick: () => configureTailscale(ts.serve_port || 8443, true),
              }, "Disable Serve")
            : null
        )
      )
    );

    // 2. Child Accounts & 1-Click Enrollment
    const uInput = el("input", { type: "text", placeholder: "Linux username (e.g. alex)", required: "true" });
    const dInput = el("input", { type: "text", placeholder: "Display name (e.g. Alex)" });
    const candidates = setup.candidate_accounts || [];

    root.appendChild(
      el("div", { class: "card" },
        makeEyebrow("Household Accounts", `${kids.length} enrolled`),
        ...(kids.length === 0
          ? [el("div", { class: "empty" }, "No enrolled child accounts yet.")]
          : kids.map((k) => {
              const c = k.status.child;
              const confirming = state.confirmRemoveKid === c.username;
              return el("div", { class: "list-row" },
                el("div", { class: "kid-id" },
                  el("div", { class: "avatar", style: "width:32px;height:32px;font-size:12px;" }, initials(c.display_name)),
                  el("div", null,
                    el("div", { style: "font-weight:500;" }, c.display_name),
                    el("div", { class: "kid-sub mono" }, `@${c.username} · uid ${c.uid}`)
                  )
                ),
                confirming
                  ? el("div", { class: "btn-row" },
                      el("button", {
                        class: "btn danger sm",
                        type: "button",
                        onClick: async () => {
                          try {
                            await api("DELETE", `/api/kids/${encodeURIComponent(c.username)}`);
                            state.confirmRemoveKid = "";
                            showToast(`Unenrolled ${c.display_name}`);
                            refreshOverview();
                          } catch (err) { showToast(err.message); }
                        },
                      }, "Confirm Remove"),
                      el("button", {
                        class: "btn sm",
                        type: "button",
                        onClick: () => { state.confirmRemoveKid = ""; renderSettings(); },
                      }, "Cancel")
                    )
                  : el("button", {
                      class: "btn danger sm",
                      type: "button",
                      onClick: () => { state.confirmRemoveKid = c.username; renderSettings(); },
                    }, "Remove")
              );
            })),
        el("div", { style: "margin-top:14px;border-top:1px solid var(--line);padding-top:14px;" },
          el("div", { class: "kid-sub", style: "margin-bottom:8px;" }, "Starter preset for new child accounts:"),
          el("div", { class: "btn-row", style: "margin-bottom:10px;" },
            ...SCHEDULE_PRESETS.map((p) =>
              el("button", {
                class: `btn chip${state.enrollPreset === p.id ? " selected" : ""}`,
                type: "button",
                onClick: () => { state.enrollPreset = p.id; renderSettings(); },
              }, p.label)
            )
          ),
          candidates.length > 0
            ? el("div", { class: "btn-row", style: "margin-bottom:10px;" },
                ...candidates.map((c) =>
                  el("button", {
                    class: "btn hot sm",
                    type: "button",
                    onClick: () => enrollChildWithPreset(c.username, c.display_name, state.enrollPreset),
                  }, `+ 1-Click Enroll ${c.display_name} (@${c.username})`)
                )
              )
            : null,
          el("form", {
            onSubmit: async (e) => {
              e.preventDefault();
              const ok = await enrollChildWithPreset(uInput.value, dInput.value, state.enrollPreset);
              if (ok) {
                uInput.value = "";
                dInput.value = "";
              }
            },
          },
            el("div", { class: "form-grid two" },
              el("label", { class: "field" }, "Linux username", uInput),
              el("label", { class: "field" }, "Display name", dInput)
            ),
            el("div", { class: "btn-row", style: "margin-top:12px;" },
              el("button", { class: "btn hot", type: "submit" }, "Enroll Child")
            )
          )
        )
      )
    );

    // 3. Parent PIN
    const pinInput = el("input", {
      type: "text",
      class: "pin-mask",
      inputmode: "numeric",
      spellcheck: "false",
      autocapitalize: "off",
      autocorrect: "off",
      minlength: "4",
      maxlength: "32",
      placeholder: "4–32 characters",
      required: "true",
    });
    root.appendChild(
      el("form", {
        class: "card",
        onSubmit: async (e) => {
          e.preventDefault();
          const val = pinInput.value;
          pinInput.value = "";
          try {
            await api("POST", "/api/settings/pin", { pin: val });
            showToast("Parent PIN updated");
            refreshOverview();
          } catch (err) { showToast(err.message); }
        },
      },
        el("div", { class: "card-head" },
          el("div", null,
            makeEyebrow("Security", "Argon2id + 3-Strikes Backoff"),
            el("div", { class: "kid-name" }, "Local Parent PIN"),
            el("div", { class: "kid-sub" }, "Used on a child's Linux desktop for instant local unlocks.")
          ),
          makePill(setup.pin_configured ? "ok" : "warn", setup.pin_configured ? "Configured" : "Not Set")
        ),
        el("div", { class: "inline-form" },
          pinInput,
          el("button", { class: "btn hot", type: "submit" }, setup.pin_configured ? "Rotate PIN" : "Set PIN")
        )
      )
    );

    // 4. Remote Screen Assist (Omarchy / Gliff)
    const remote = state.overview.remote || { keys: [], children: [] };
    const remoteReady = Boolean(remote.gliff_server_installed && remote.sshd_active && remote.sshd_config_installed);
    const remoteHost = remote.tailscale_host || window.location.hostname || "localhost";
    const keyLabelInput = el("input", {
      type: "text",
      maxlength: "48",
      placeholder: "Guardian name (e.g. Dad)",
      required: "true",
    });
    const keyPubInput = el("input", {
      type: "text",
      class: "mono",
      placeholder: "ssh-ed25519 AAAA... guardian@laptop",
      required: "true",
    });
    const remoteKeys = remote.keys || [];
    const remoteKids = remote.children || [];

    root.appendChild(
      el("div", { class: "card" },
        el("div", { class: "card-head" },
          el("div", null,
            makeEyebrow("Remote Screen Assist", "Omarchy-First via Gliff"),
            el("div", { class: "kid-name" }, "Parent Screen View & Assist"),
            el("div", { class: "kid-sub" }, "Connect from a guardian desktop with gliff over Tailscale SSH. Keys live under /etc/vesper/authorized_keys (tamper-proof), and the guardian's name is visibly shown in the child's bar while viewing.")
          ),
          makePill(remoteReady ? "ok" : "warn", remoteReady ? "Ready" : "Setup Needed")
        ),
        el("div", { class: "btn-row", style: "margin-bottom:12px;gap:6px;" },
          makePill(remote.gliff_server_installed ? "ok" : "danger", remote.gliff_server_installed ? "gliff-server" : "gliff-server missing"),
          makePill(remote.sshd_active ? "ok" : "warn", remote.sshd_active ? "sshd active" : "sshd inactive"),
          makePill(remote.sshd_config_installed ? "ok" : "warn", remote.sshd_config_installed ? "sshd drop-in" : "sshd drop-in missing")
        ),
        !remote.gliff_server_installed
          ? el("div", { class: "kid-sub", style: "margin-bottom:12px;" }, "Gliff ships preinstalled on Omarchy. On other Linux desktops, install gliff on both guardian and child machines.")
          : null,
        el("div", { style: "margin-top:8px;border-top:1px solid var(--line);padding-top:12px;" },
          el("div", { class: "kid-sub", style: "margin-bottom:8px;font-weight:500;" }, "Child Remote Access"),
          ...(remoteKids.length === 0
            ? [el("div", { class: "empty" }, "Enroll a child account first to enable Gliff screen assist.")]
            : remoteKids.map((rk) => {
                const gliffCmd = `gliff ${rk.username}@${remoteHost}`;
                return el("div", { class: "list-row" },
                  el("div", null,
                    el("div", { style: "font-weight:500;font-size:13.5px;" }, rk.display_name),
                    el("div", { class: "kid-sub mono" }, rk.active_session
                      ? `@${rk.username} · ${rk.active_session.guardian_name} viewing now`
                      : `@${rk.username}`)
                  ),
                  el("div", { class: "btn-row", style: "gap:6px;" },
                    rk.enabled
                      ? el("button", {
                          class: "btn sm",
                          type: "button",
                          title: `Copy ${gliffCmd}`,
                          onClick: () => copyText(gliffCmd, `Copied: ${gliffCmd}`),
                        }, "Copy Command")
                      : null,
                    el("button", {
                      class: rk.enabled ? "btn danger sm" : "btn ok sm",
                      type: "button",
                      onClick: async () => {
                        try {
                          await api("POST", `/api/kids/${encodeURIComponent(rk.username)}/remote`, {
                            enabled: !rk.enabled,
                          });
                          showToast(!rk.enabled
                            ? `Enabled Gliff screen assist for ${rk.display_name}`
                            : `Disabled Gliff screen assist for ${rk.display_name}`);
                          refreshOverview();
                        } catch (err) { showToast(err.message); }
                      },
                    }, rk.enabled ? "Disable" : "Enable")
                  )
                );
              }))
        ),
        el("div", { style: "margin-top:14px;border-top:1px solid var(--line);padding-top:12px;" },
          el("div", { class: "kid-sub", style: "margin-bottom:8px;font-weight:500;" }, `Authorized Guardian SSH Keys (${remoteKeys.length})`),
          ...(remoteKeys.length === 0
            ? [el("div", { class: "empty" }, "No guardian SSH keys registered yet. Add a guardian's SSH public key below to allow gliff connections.")]
            : remoteKeys.map((k) => {
                const shortKey = k.public_key.length > 56
                  ? `${k.public_key.slice(0, 32)}…${k.public_key.slice(-18)}`
                  : k.public_key;
                return el("div", { class: "list-row" },
                  el("div", null,
                    el("div", { style: "font-weight:500;font-size:13.5px;" }, k.label),
                    el("div", { class: "kid-sub mono" }, shortKey)
                  ),
                  el("button", {
                    class: "btn danger sm",
                    type: "button",
                    onClick: async () => {
                      try {
                        await api("DELETE", `/api/remote/keys/${encodeURIComponent(k.id)}`);
                        showToast(`Removed guardian key "${k.label}"`);
                        refreshOverview();
                      } catch (err) { showToast(err.message); }
                    },
                  }, "Remove")
                );
              })),
          el("form", {
            style: "margin-top:12px;",
            onSubmit: async (e) => {
              e.preventDefault();
              try {
                await api("POST", "/api/remote/keys", {
                  label: keyLabelInput.value.trim(),
                  public_key: keyPubInput.value.trim(),
                });
                keyLabelInput.value = "";
                keyPubInput.value = "";
                showToast("Guardian SSH key added");
                refreshOverview();
              } catch (err) { showToast(err.message); }
            },
          },
            el("div", { class: "form-grid two" },
              el("label", { class: "field" }, "Guardian name (shown on child's bar)", keyLabelInput),
              el("label", { class: "field" }, "SSH public key", keyPubInput)
            ),
            el("div", { class: "btn-row", style: "margin-top:12px;" },
              el("button", { class: "btn hot", type: "submit" }, "Add Guardian Key")
            )
          )
        )
      )
    );

    // 5. System Updates & Remote App Installs
    const maint = state.overview.maint || { devices: [], jobs: [] };
    const maintDevices = maint.devices || [];
    const maintJobs = maint.jobs || [];
    const totalPendingUpdates = maintDevices.reduce(
      (acc, d) => acc + (d.pending_system_updates || 0) + (d.pending_flatpak_updates || 0),
      0
    );
    const anyRebootNeeded = maintDevices.some((d) => d.reboot_required);
    const devSelect = el(
      "select",
      null,
      ...maintDevices.map((d) =>
        el("option", { value: d.device_id }, `${d.device_name}${d.is_local ? " (this host)" : d.online ? " (online)" : " (offline)"}`)
      )
    );
    const srcSelect = el(
      "select",
      null,
      el("option", { value: "system" }, "System package (pacman / apt / dnf)"),
      el("option", { value: "flatpak" }, "Flatpak (Flathub App ID)")
    );
    const pkgInput = el("input", {
      type: "text",
      class: "mono",
      placeholder: "e.g. blender, vlc, or org.gimp.GIMP",
      required: "true",
    });

    const triggerMaint = async (payload, toastMsg) => {
      try {
        await api("POST", "/api/maint/jobs", payload);
        showToast(toastMsg);
        refreshOverview();
      } catch (err) {
        showToast(err.message);
      }
    };

    const fmtMaintAction = (j) => {
      if (j.action === "check_updates") return "Check Updates";
      if (j.action === "system_update") return "System & Omarchy Update";
      if (j.action === "install_package") return `Install ${j.package_name || "app"} (${j.source || "system"})`;
      if (j.action === "remove_package") return `Remove ${j.package_name || "app"} (${j.source || "system"})`;
      if (j.action === "reboot") return "Reboot Machine";
      return j.action;
    };

    const maintStatusPill = (status) => {
      if (status === "succeeded") return makePill("ok", "Succeeded");
      if (status === "failed") return makePill("danger", "Failed");
      if (status === "running") return makePill("warn", "Running");
      return makePill("", "Queued");
    };

    root.appendChild(
      el("div", { class: "card" },
        el("div", { class: "card-head" },
          el("div", null,
            makeEyebrow("System Maintenance", "Updates & App Installs Without Giving Kids Sudo"),
            el("div", { class: "kid-name" }, "Remote Updates & App Installs"),
            el("div", { class: "kid-sub" }, "Run unattended Omarchy/system updates, install approved packages or Flatpaks, and reboot synced machines inside an isolated systemd maintenance unit.")
          ),
          makePill(
            anyRebootNeeded ? "warn" : totalPendingUpdates > 0 ? "warn" : "ok",
            anyRebootNeeded ? "Reboot Needed" : totalPendingUpdates > 0 ? `${totalPendingUpdates} Updates` : "Up to Date"
          )
        ),
        ...maintDevices.map((d) => {
          const pendingTotal = (d.pending_system_updates || 0) + (d.pending_flatpak_updates || 0);
          const isRebootConfirm = state.confirmRebootDevice === d.device_id;
          const distroLabel = d.is_omarchy ? "Omarchy" : (d.distro || "Linux");
          return el("div", { class: "list-row", style: "flex-wrap:wrap;gap:8px;" },
            el("div", null,
              el("div", { style: "font-weight:500;font-size:13.5px;" },
                d.device_name,
                d.is_local ? " · This Host" : ""
              ),
              el("div", { class: "kid-sub mono" },
                `${distroLabel} (${d.pkg_manager}${d.has_flatpak ? " + flatpak" : ""}) · ${pendingTotal} pending${d.reboot_required ? " · REBOOT NEEDED" : ""}`
              )
            ),
            el("div", { class: "btn-row", style: "gap:6px;" },
              el("button", {
                class: "btn sm",
                type: "button",
                disabled: Boolean(d.active_job_id),
                onClick: () => triggerMaint({ device_id: d.device_id, action: "check_updates" }, `Checking updates on ${d.device_name}`),
              }, "Check"),
              el("button", {
                class: pendingTotal > 0 ? "btn hot sm" : "btn ok sm",
                type: "button",
                disabled: Boolean(d.active_job_id),
                onClick: () => triggerMaint({ device_id: d.device_id, action: "system_update" }, `Queued update on ${d.device_name}`),
              }, d.active_job_id ? "Running…" : "Update Now"),
              isRebootConfirm
                ? el("div", { class: "btn-row", style: "gap:4px;" },
                    el("button", {
                      class: "btn danger sm",
                      type: "button",
                      onClick: () => {
                        state.confirmRebootDevice = "";
                        triggerMaint({ device_id: d.device_id, action: "reboot" }, `Reboot scheduled for ${d.device_name}`);
                      },
                    }, "Confirm Reboot"),
                    el("button", {
                      class: "btn sm",
                      type: "button",
                      onClick: () => { state.confirmRebootDevice = ""; renderSettings(); },
                    }, "Cancel")
                  )
                : el("button", {
                    class: d.reboot_required ? "btn danger sm" : "btn sm",
                    type: "button",
                    onClick: () => { state.confirmRebootDevice = d.device_id; renderSettings(); },
                  }, "Reboot")
            )
          );
        }),
        el("div", { style: "margin-top:14px;border-top:1px solid var(--line);padding-top:12px;" },
          el("div", { class: "kid-sub", style: "margin-bottom:8px;font-weight:500;" }, "Install or Remove Approved Package / Flatpak"),
          el("form", {
            onSubmit: async (e) => {
              e.preventDefault();
              const pkg = pkgInput.value.trim();
              if (!pkg) return;
              const targetDev = devSelect.value || (maintDevices[0] && maintDevices[0].device_id) || null;
              await triggerMaint(
                { device_id: targetDev, action: "install_package", source: srcSelect.value, package_name: pkg },
                `Queued install of ${pkg}`
              );
              pkgInput.value = "";
            },
          },
            el("div", { class: "form-grid two" },
              el("label", { class: "field" }, "Target machine", devSelect),
              el("label", { class: "field" }, "Package source", srcSelect)
            ),
            el("div", { class: "inline-form", style: "margin-top:10px;" },
              pkgInput,
              el("button", { class: "btn hot", type: "submit" }, "Install"),
              el("button", {
                class: "btn danger",
                type: "button",
                onClick: async () => {
                  const pkg = pkgInput.value.trim();
                  if (!pkg) {
                    showToast("Enter a package name or Flatpak ID to remove");
                    return;
                  }
                  const targetDev = devSelect.value || (maintDevices[0] && maintDevices[0].device_id) || null;
                  await triggerMaint(
                    { device_id: targetDev, action: "remove_package", source: srcSelect.value, package_name: pkg },
                    `Queued removal of ${pkg}`
                  );
                  pkgInput.value = "";
                },
              }, "Remove")
            )
          )
        ),
        maintJobs.length > 0
          ? el("div", { style: "margin-top:14px;border-top:1px solid var(--line);padding-top:12px;" },
              el("div", { class: "kid-sub", style: "margin-bottom:8px;font-weight:500;" }, `Recent Maintenance Jobs (${maintJobs.length})`),
              ...maintJobs.slice(0, 8).map((j) => {
                const expanded = state.expandedMaintJob === j.id;
                return el("div", { style: "padding:8px 0;border-bottom:1px solid var(--line);" },
                  el("div", { class: "list-row", style: "border:none;padding:0;" },
                    el("div", null,
                      el("div", { style: "font-weight:500;font-size:13px;" }, `${fmtMaintAction(j)} · ${j.device_name}`),
                      el("div", { class: "kid-sub mono" }, j.summary || j.status)
                    ),
                    el("div", { class: "btn-row", style: "gap:6px;" },
                      maintStatusPill(j.status),
                      j.log_tail
                        ? el("button", {
                            class: "btn sm",
                            type: "button",
                            onClick: () => {
                              state.expandedMaintJob = expanded ? "" : j.id;
                              renderSettings();
                            },
                          }, expanded ? "Hide Log" : "Log")
                        : null
                    )
                  ),
                  expanded
                    ? el("pre", {
                        class: "mono",
                        style: "margin-top:8px;padding:10px;border-radius:8px;background:rgba(0,0,0,0.28);font-size:11.5px;max-height:220px;overflow:auto;white-space:pre-wrap;word-break:break-word;",
                      }, j.log_tail || "(no output yet)")
                    : null
                );
              })
            )
          : null
      )
    );

    // 6. Phone Notifications (ntfy / webhook) & Weekly Digest
    const notif = state.overview.notifications || {};
    const hookInput = el("input", { type: "url", value: notif.webhook_url || "", placeholder: "https://ntfy.your-tailnet.ts.net/vesper" });
    const pwaInput = el("input", { type: "url", value: notif.pwa_url || pwaUrl, placeholder: "https://host.your-tailnet.ts.net:8443" });
    const weeklyDigestBox = makeCheckbox(notif.weekly_digest === true, "Send automated Sunday evening 7-day family summary");
    root.appendChild(
      el("form", {
        class: "card",
        onSubmit: async (e) => {
          e.preventDefault();
          try {
            await api("PUT", "/api/settings/notifications", {
              webhook_url: hookInput.value.trim(),
              pwa_url: pwaInput.value.trim(),
              on_requests: true,
              on_security_alerts: true,
              weekly_digest: weeklyDigestBox.input.checked,
            });
            showToast("Notification settings saved");
            refreshOverview();
          } catch (err) { showToast(err.message); }
        },
      },
        makeEyebrow("Alerts", "Phone Push via ntfy / Webhook"),
        el("div", { class: "kid-sub" }, "Get instant notifications when a child asks for more time, triggers 3 failed PIN attempts, or weekly Sunday summaries."),
        el("div", { class: "form-grid" },
          el("label", { class: "field" }, "ntfy or webhook URL", hookInput),
          el("label", { class: "field" }, "PWA click-through URL", pwaInput)
        ),
        el("div", { style: "margin-top:10px;" }, weeklyDigestBox.el),
        el("div", { class: "btn-row", style: "margin-top:14px;" },
          el("button", { class: "btn hot", type: "submit" }, "Save Alerts"),
          el("button", {
            class: "btn",
            type: "button",
            onClick: async () => {
              try {
                await api("POST", "/api/settings/notifications/test");
                showToast("Test notification sent");
              } catch (err) { showToast(err.message); }
            },
          }, "Send Test"),
          el("button", {
            class: "btn",
            type: "button",
            onClick: async () => {
              try {
                await api("POST", "/api/settings/notifications/digest");
                showToast("Weekly summary sent");
              } catch (err) { showToast(err.message); }
            },
          }, "Send Weekly Summary")
        )
      )
    );

    // 6b. Co-Guardians (Mom + Dad), Reward Presets & PAM Login Gate
    const coGuardians = (setup && setup.co_guardians) || [];
    const coGuardianInput = el("input", {
      type: "email",
      placeholder: "parent2@example.com (Tailscale login)",
    });
    const currentPresets = (setup && setup.reward_presets) || [
      { label: "Chores", minutes: 30 },
      { label: "Reading", minutes: 30 },
      { label: "Homework", minutes: 15 },
    ];
    const presetsInput = el("input", {
      type: "text",
      value: currentPresets.map((p) => `${p.label}:${p.minutes}`).join(", "),
      placeholder: "Chores:30, Reading:30, Homework:15",
    });
    const pamInfo = (setup && setup.pam) || { installed: false, helper_present: false, target_file: null };
    root.appendChild(
      el("div", { class: "card" },
        makeEyebrow("Household & Security", "Co-Guardians, Rewards & PAM Login Gate"),
        el("div", { class: "kid-sub", style: "margin-bottom:8px;font-weight:500;" }, "Co-Guardians (Additional Tailscale Logins)"),
        ...(coGuardians.length === 0
          ? [el("div", { class: "kid-sub", style: "margin-bottom:8px;" }, "Only the Primary Owner can open the Tailscale console right now. Add a second parent's Tailscale login below.")]
          : coGuardians.map((cg) =>
              el("div", { class: "list-row" },
                el("span", { class: "mono", style: "font-size:13px;" }, cg),
                el("button", {
                  class: "btn danger sm",
                  type: "button",
                  onClick: async () => {
                    try {
                      await api("DELETE", `/api/setup/guardians/${encodeURIComponent(cg)}`);
                      showToast(`Removed Co-Guardian ${cg}`);
                      refreshOverview();
                    } catch (err) { showToast(err.message); }
                  },
                }, "Remove")
              )
            )),
        el("form", {
          style: "margin-top:8px;",
          onSubmit: async (e) => {
            e.preventDefault();
            const login = coGuardianInput.value.trim();
            if (!login) return;
            try {
              await api("POST", "/api/setup/guardians", { login });
              coGuardianInput.value = "";
              showToast(`Added Co-Guardian ${login}`);
              refreshOverview();
            } catch (err) { showToast(err.message); }
          },
        },
          el("div", { class: "btn-row" },
            el("div", { style: "flex:1;min-width:200px;" }, coGuardianInput),
            el("button", { class: "btn hot sm", type: "submit" }, "+ Add Co-Guardian")
          )
        ),
        el("form", {
          style: "margin-top:14px;border-top:1px solid var(--line);padding-top:12px;",
          onSubmit: async (e) => {
            e.preventDefault();
            const parsed = presetsInput.value
              .split(",")
              .map((part) => part.trim())
              .filter(Boolean)
              .map((part) => {
                const [lbl, minsRaw] = part.split(":");
                return { label: (lbl || "").trim(), minutes: Number((minsRaw || "").trim()) };
              })
              .filter((p) => p.label && Number.isFinite(p.minutes) && p.minutes > 0);
            if (parsed.length === 0) {
              showToast("Use format: Chores:30, Reading:30, Homework:15");
              return;
            }
            try {
              await api("PUT", "/api/settings/rewards", { presets: parsed });
              showToast("Quick-grant reward presets saved");
              refreshOverview();
            } catch (err) { showToast(err.message); }
          },
        },
          el("label", { class: "field" }, "Overview Quick-Grant Reward Presets (Label:Minutes)", presetsInput),
          el("div", { class: "btn-row", style: "margin-top:8px;" },
            el("button", { class: "btn sm", type: "submit" }, "Save Reward Presets")
          )
        ),
        el("div", { style: "margin-top:14px;border-top:1px solid var(--line);padding-top:12px;" },
          el("div", { class: "card-head", style: "margin-bottom:6px;" },
            el("div", null,
              el("div", { style: "font-weight:500;font-size:13.5px;" }, "PAM Bedtime & Lockout Login Gate"),
              el("div", { class: "kid-sub mono" }, pamInfo.installed
                ? `Active in ${pamInfo.target_file || "/etc/pam.d"}`
                : `Not enabled yet${pamInfo.target_file ? ` (target: ${pamInfo.target_file})` : ""}`)
            ),
            makePill(pamInfo.installed ? "ok" : "warn", pamInfo.installed ? "Active" : "Optional")
          ),
          !pamInfo.installed
            ? el("div", { class: "code-line" },
                el("code", null, "sudo vesperctl setup pam --enable"),
                el("button", {
                  class: "btn sm",
                  type: "button",
                  onClick: () => copyText("sudo vesperctl setup pam --enable", "PAM setup command copied"),
                }, "Copy")
              )
            : null
        ),
        (() => {
          const importInput = el("input", {
            type: "file",
            accept: ".json,application/json",
            style: "display:none;",
          });
          importInput.addEventListener("change", async () => {
            const file = importInput.files && importInput.files[0];
            if (!file) return;
            try {
              const text = await file.text();
              const parsed = JSON.parse(text);
              const res = await api("POST", "/api/backup/import", parsed);
              const p = res.data && res.data.payload;
              showToast(p ? `Imported backup (${p.children_updated} updated, ${p.children_skipped} skipped)` : "Backup imported");
              refreshOverview();
            } catch (err) {
              showToast(`Import failed: ${err.message}`);
            } finally {
              importInput.value = "";
            }
          });
          return el("div", { style: "margin-top:14px;border-top:1px solid var(--line);padding-top:12px;" },
            el("div", { style: "font-weight:500;font-size:13.5px;margin-bottom:4px;" }, "Portable Config Backup & Restore"),
            el("div", { class: "kid-sub", style: "margin-bottom:8px;" }, "Export or restore schedules, app rules, web filters, Co-Guardians, and reward presets (never includes PINs or tokens)."),
            el("div", { class: "btn-row" },
              el("a", {
                class: "btn sm",
                href: "/api/backup/export",
                download: "vesper-backup.json",
                style: "text-decoration:none;",
              }, "Export Backup (.json)"),
              el("button", {
                class: "btn sm",
                type: "button",
                onClick: () => importInput.click(),
              }, "Import Backup (.json)"),
              importInput
            )
          );
        })()
      )
    );

    // 7. Multi-Machine Sync, Auto-Discovery & 6-Digit Code Pairing
    const sync = state.overview.sync || { role: "standalone", devices: [], unclaimed: [] };
    const devices = sync.devices || [];
    const unclaimed = sync.unclaimed || [];
    const syncWebAccess = (setup && setup.web_access) || {};
    const defaultKid = (kids[0] && kids[0].status && kids[0].status.child && kids[0].status.child.username) || "alex";
    const pairNameInput = el("input", {
      type: "text",
      placeholder: "e.g. alex-laptop",
      value: state.pairingMachineName || "kids-pc",
    });
    const pairKidInput = el("input", {
      type: "text",
      placeholder: "e.g. alex (or alex, sam)",
      value: state.pairingKidName !== undefined ? state.pairingKidName : defaultKid,
    });
    const buildSpokeOneLiner = (p) => {
      const targetHub = p.hub_url || p.lan_hub_url || "https://<this-host>.<your-tailnet>.ts.net:8443";
      const safeName = (pairNameInput.value || "kids-pc").trim().replace(/[^A-Za-z0-9._-]/g, "") || "kids-pc";
      const kidList = (pairKidInput.value || "")
        .split(/[\s,]+/)
        .map((k) => k.trim().replace(/[^a-z0-9_-]/g, ""))
        .filter((k) => /^[a-z_][a-z0-9_-]{0,31}$/.test(k));
      const kidArgs = kidList.map((k) => ` --kid '${k}'`).join("");
      return `curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash -s -- --spoke --hub '${targetHub}' --token '${p.sync_token}' --name '${safeName}'${kidArgs}`;
    };
    const pairCodeEl = state.hubPairing ? el("code", null, buildSpokeOneLiner(state.hubPairing)) : null;
    const syncPairPreview = () => {
      state.pairingMachineName = pairNameInput.value;
      state.pairingKidName = pairKidInput.value;
      if (pairCodeEl && state.hubPairing) {
        pairCodeEl.textContent = buildSpokeOneLiner(state.hubPairing);
      }
    };
    pairNameInput.addEventListener("input", syncPairPreview);
    pairKidInput.addEventListener("input", syncPairPreview);

    const renderUnclaimedItem = (u) => {
      const expanded = state.connectingDeviceId === u.device_id;
      const osLabel = u.is_omarchy ? "Omarchy" : (u.distro || "Linux");
      const transportLabel = u.transport === "tailscale" ? "Tailscale" : u.transport === "lan" ? "Home Wi-Fi" : "Direct";
      const cands = u.candidate_users || [];
      const candNames = cands.map((c) => c.username).join(", ");

      let connectForm = null;
      if (expanded) {
        const codeInput = el("input", {
          type: "text",
          class: "mono",
          placeholder: "482-917",
          inputmode: "numeric",
          maxlength: "9",
        });
        const nameInput = el("input", {
          type: "text",
          value: u.hostname || "kids-pc",
          placeholder: "e.g. alex-laptop",
        });
        const kidBoxes = cands.map((c) => ({
          username: c.username,
          box: makeCheckbox(true, `${c.display_name || c.username} (@${c.username})`),
        }));
        connectForm = el("form", {
          style: "margin-top:10px;padding:12px;border:1px solid var(--line2);border-radius:10px;background:rgba(255,255,255,0.02);",
          onSubmit: async (e) => {
            e.preventDefault();
            const code = codeInput.value.trim();
            if (!code) {
              showToast("Enter the 6-digit code shown on the kid's computer");
              return;
            }
            const selectedKids = kidBoxes.filter((kb) => kb.box.input.checked).map((kb) => kb.username);
            try {
              await api("POST", "/api/pair/approve", {
                device_id: u.device_id,
                code,
                device_name: nameInput.value.trim() || u.hostname,
                kids: selectedKids,
                prefer_lan: u.transport === "lan",
              });
              state.connectingDeviceId = "";
              showToast(`Approved ${nameInput.value.trim() || u.hostname} — connecting now…`);
              refreshOverview();
              setTimeout(() => refreshOverview(true), 2500);
            } catch (err) {
              showToast(err.message);
            }
          },
        },
          el("div", { class: "kid-sub", style: "margin-bottom:8px;" }, `A 6-digit confirmation code was popped up on ${u.hostname}'s screen (also shown in its Omarchy bar or terminal) — enter it below to confirm (${u.attempts_remaining || 5} tries left):`),
          el("div", { class: "form-grid two" },
            el("label", { class: "field" }, "6-digit Pair Code", codeInput),
            el("label", { class: "field" }, "Friendly machine name", nameInput)
          ),
          kidBoxes.length > 0
            ? el("div", { style: "margin-top:10px;" },
                el("div", { class: "kid-sub", style: "margin-bottom:6px;font-weight:500;" }, "Auto-enroll detected child account(s) on this computer:"),
                ...kidBoxes.map((kb) => el("div", { style: "margin-bottom:4px;" }, kb.box.el))
              )
            : null,
          el("div", { class: "btn-row", style: "margin-top:10px;" },
            el("button", { class: "btn hot sm", type: "submit" }, "Confirm & Pair Machine"),
            el("button", {
              class: "btn sm",
              type: "button",
              onClick: () => { state.connectingDeviceId = ""; renderSetup(); },
            }, "Cancel")
          )
        );
      }

      return el("div", { style: "padding:10px 0;border-bottom:1px solid var(--line);" },
        el("div", { class: "card-head", style: "margin:0;" },
          el("div", null,
            el("div", { style: "font-weight:500;font-size:13.5px;" }, u.hostname),
            el("div", { class: "kid-sub mono" }, `${osLabel} · v${u.version}${u.address ? ` · ${u.address}` : ""}${candNames ? ` · accounts: ${candNames}` : ""}`)
          ),
          el("div", { class: "btn-row", style: "gap:6px;" },
            makePill("plan", transportLabel),
            el("button", {
              class: expanded ? "btn sm" : "btn hot sm",
              type: "button",
              onClick: async () => {
                if (expanded) {
                  state.connectingDeviceId = "";
                  renderSetup();
                  return;
                }
                state.connectingDeviceId = u.device_id;
                renderSetup();
                try {
                  await api("POST", "/api/pair/challenge", { device_id: u.device_id });
                  showToast(`Code popped up on ${u.hostname} — enter it to confirm`);
                } catch (_) {}
              },
            }, expanded ? "Close" : "Connect")
          )
        ),
        connectForm
      );
    };

    root.appendChild(
      el("div", { class: "card" },
        el("div", { class: "card-head" },
          el("div", null,
            makeEyebrow("Multi-Machine Sync", "Pooled Screen Time, Gliff Keys & Remote Updates"),
            el("div", { class: "kid-name" }, sync.device_name || "This Host"),
            el("div", { class: "kid-sub mono" }, `role: ${sync.role || "standalone"} · v${state.overview.version || "0.6.0"}`)
          ),
          makePill(sync.role === "standalone" ? "" : "ok", sync.role || "standalone")
        ),
        ...(devices.length === 0
          ? []
          : [
              el("div", { class: "kid-sub", style: "margin-bottom:6px;font-weight:500;" }, "Paired Kids' Computers"),
              ...devices.map((d) => {
                const hostInfo = d.ssh_host || d.lan_ip || "";
                const activeInfo = (d.active_users && d.active_users.length > 0)
                  ? ` · active: ${d.active_users.join(", ")}`
                  : "";
                return el("div", { class: "list-row" },
                  el("div", null,
                    el("div", { style: "font-weight:500;font-size:13.5px;" }, d.device_name),
                    el("div", { class: "kid-sub mono" }, `${d.device_id} · v${d.version}${hostInfo ? ` · ${hostInfo}` : ""}${activeInfo}`)
                  ),
                  el("div", { class: "btn-row", style: "gap:6px;" },
                    d.gliff_ready ? makePill("ok", "Gliff") : null,
                    makePill(d.online ? "ok" : "", d.online ? "Online" : "Offline"),
                    el("button", {
                      class: "btn danger sm",
                      type: "button",
                      onClick: async () => {
                        if (!confirm(`Remove synced device "${d.device_name}" from this Hub?`)) return;
                        try {
                          await api("DELETE", `/api/sync/devices/${encodeURIComponent(d.device_id)}`);
                          showToast(`Removed ${d.device_name}`);
                          refreshOverview();
                        } catch (err) { showToast(err.message); }
                      },
                    }, "Remove")
                  )
                );
              }),
            ]),
        sync.role !== "spoke"
          ? el("div", { style: "margin-top:14px;border-top:1px solid var(--line);padding-top:12px;" },
              el("div", { class: "card-head", style: "margin-bottom:6px;" },
                el("div", null,
                  el("div", { style: "font-weight:500;font-size:13.5px;" }, "Add a Kid's Computer (Auto-Discovery + 6-Digit Code)"),
                  el("div", { class: "kid-sub" }, "Run the standard install command on your kid's computer — it appears here automatically over Home Wi-Fi or Tailscale.")
                ),
                el("button", {
                  class: "btn sm",
                  type: "button",
                  onClick: () => refreshOverview(false),
                }, "Scan")
              ),
              el("div", { class: "code-line", style: "margin-bottom:10px;" },
                el("code", null, "curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash"),
                el("button", {
                  class: "btn sm",
                  type: "button",
                  onClick: () => copyText("curl -fsSL https://pkg.deusvult.dev/vesper.sh | bash", "Install command copied"),
                }, "Copy")
              ),
              (!ts.serve_active && !syncWebAccess.lan_enabled)
                ? el("div", { class: "kid-sub", style: "color:var(--warn);margin-bottom:8px;" }, "Enable either Home Wi-Fi (LAN) or Tailscale Serve above so nearby kid computers can discover this Hub.")
                : null,
              (syncWebAccess.lan_enabled && syncWebAccess.ufw_active && !ts.serve_active)
                ? el("div", { class: "kid-sub mono", style: "margin-bottom:8px;" }, "Firewall tip (Home Wi-Fi discovery on this Hub): sudo ufw allow 8480/tcp && sudo ufw allow 8481/udp")
                : null,
              unclaimed.length === 0
                ? el("div", { class: "empty", style: "margin:8px 0;" }, "Waiting for an unclaimed Vesper computer on Home Wi-Fi or Tailscale…")
                : el("div", null, ...unclaimed.map(renderUnclaimedItem)),
              el("div", { class: "btn-row", style: "margin-top:12px;" },
                el("button", {
                  class: "btn sm",
                  type: "button",
                  onClick: () => {
                    state.showManualPairing = !state.showManualPairing;
                    renderSetup();
                  },
                }, state.showManualPairing ? "Hide Manual 1-Line Command" : "Manual 1-Line Command (Advanced)"),
                sync.role === "hub"
                  ? el("button", {
                      class: "btn sm",
                      type: "button",
                      onClick: async () => {
                        if (!confirm("Rotate the Hub sync token? Paired kid machines will need the new token to keep syncing.")) return;
                        try {
                          const res = await api("POST", "/api/sync/rotate-token", {});
                          state.hubPairing = (res.data && res.data.payload) || null;
                          state.showManualPairing = true;
                          showToast("Hub sync token rotated");
                          refreshOverview();
                        } catch (err) { showToast(err.message); }
                      },
                    }, "Rotate Sync Token")
                  : null
              ),
              state.showManualPairing
                ? el("div", { style: "margin-top:10px;padding-top:10px;border-top:1px solid var(--line);" },
                    el("form", {
                      onSubmit: async (e) => {
                        e.preventDefault();
                        state.pairingMachineName = pairNameInput.value.trim() || "kids-pc";
                        state.pairingKidName = pairKidInput.value.trim();
                        try {
                          const res = await api("POST", "/api/sync/pairing", {});
                          state.hubPairing = (res.data && res.data.payload) || null;
                          showToast("Hub pairing command ready");
                          refreshOverview();
                        } catch (err) { showToast(err.message); }
                      },
                    },
                      el("div", { class: "form-grid two" },
                        el("label", { class: "field" }, "Kid's machine name", pairNameInput),
                        el("label", { class: "field" }, "Child Linux username", pairKidInput)
                      ),
                      el("div", { class: "btn-row", style: "margin-top:10px;" },
                        el("button", { class: "btn hot sm", type: "submit" }, state.hubPairing ? "Refresh Pairing Command" : "Generate Manual Spoke Command")
                      )
                    ),
                    state.hubPairing
                      ? el("div", { style: "margin-top:10px;" },
                          el("div", { class: "code-line" },
                            pairCodeEl,
                            el("button", {
                              class: "btn sm",
                              type: "button",
                              onClick: () => copyText(buildSpokeOneLiner(state.hubPairing), "Kid machine 1-liner copied"),
                            }, "Copy")
                          )
                        )
                      : null
                  )
                : null
            )
          : null
      )
    );
  }

  function connectSse() {
    if (state.sseConnected) return;
    state.sseConnected = true;
    const dot = document.getElementById("sseDot");
    const label = document.getElementById("sseLabel");
    const mPill = document.getElementById("mobileLivePill");
    const mLabel = document.getElementById("mobileSseLabel");
    const es = new EventSource("/api/events");
    es.onopen = () => {
      dot.classList.add("live");
      label.textContent = "Live";
      mPill.className = "pill ok mobile-live";
      mLabel.textContent = "Live";
    };
    es.onerror = () => {
      dot.classList.remove("live");
      label.textContent = "Reconnecting";
      mPill.className = "pill warn mobile-live";
      mLabel.textContent = "Syncing";
    };
    es.addEventListener("vesper", (ev) => {
      try {
        const parsed = JSON.parse(ev.data);
        if (parsed.event === "theme_changed" && parsed.theme) {
          applyTheme(parsed.theme);
          return;
        }
        if (parsed.event === "request_created" && parsed.request) {
          showToast(`${parsed.request.username} requested +${parsed.request.requested_mins}m`);
        } else if (parsed.event === "security_alert") {
          showToast(`Security alert: ${parsed.message}`);
        } else if (parsed.event === "remote_session_changed") {
          const who = parsed.guardian_name || "Guardian";
          showToast(parsed.active ? `${who} started viewing ${parsed.username}` : `${who} stopped viewing ${parsed.username}`);
        } else if (parsed.event === "maint_job_updated" && parsed.job) {
          const j = parsed.job;
          if (j.status === "succeeded" || j.status === "failed") {
            showToast(`${j.device_name}: ${j.summary || j.status}`);
          }
        } else if (parsed.event === "unclaimed_devices_changed" && parsed.count > 0) {
          showToast("New unclaimed Vesper computer found — open Setup to connect");
        }
      } catch (_) {}
      refreshOverview(true);
    });
  }

  document.querySelectorAll(".nav-btn").forEach((b) => {
    b.addEventListener("click", () => setTab(b.dataset.tab));
  });
  document.getElementById("refreshBtn").addEventListener("click", () => refreshOverview(false));

  document.addEventListener("keydown", (e) => {
    const tag = (e.target && e.target.tagName) ? e.target.tagName.toUpperCase() : "";
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || e.metaKey || e.ctrlKey || e.altKey) {
      return;
    }
    const tabMap = { "1": "overview", "2": "requests", "3": "rules", "4": "activity", "5": "settings" };
    if (tabMap[e.key]) {
      setTab(tabMap[e.key]);
    } else if (e.key === "r" || e.key === "R") {
      refreshOverview();
      showToast("Refreshed");
    }
  });

  const authForm = document.getElementById("authForm");
  if (authForm) {
    authForm.addEventListener("submit", async (e) => {
      e.preventDefault();
      const inp = document.getElementById("authPinInput");
      const errEl = document.getElementById("authError");
      const btn = document.getElementById("authSubmitBtn");
      const pin = inp ? inp.value.trim() : "";
      if (!pin) return;
      if (btn) btn.disabled = true;
      if (errEl) errEl.textContent = "";
      try {
        await api("POST", "/api/auth/login", { pin });
        if (inp) inp.value = "";
        hideAuthGate();
        await refreshOverview(false);
      } catch (err) {
        if (errEl) errEl.textContent = err.message || "Sign-in failed";
      } finally {
        if (btn) btn.disabled = false;
      }
    });
  }

  if ("serviceWorker" in navigator) {
    navigator.serviceWorker.register("/sw.js").catch(() => {});
  }

  async function bootstrap() {
    const hash = window.location.hash || "";
    if (hash.startsWith("#ticket=")) {
      const ticket = decodeURIComponent(hash.slice("#ticket=".length));
      try {
        history.replaceState(null, "", window.location.pathname + window.location.search);
      } catch (_) {}
      if (ticket) {
        try {
          await api("POST", "/api/auth/ticket", { ticket });
        } catch (err) {
          showAuthGate(err.message || "Launch ticket expired — sign in with Parent PIN");
          return;
        }
      }
    }
    await refreshOverview(false);
  }

  bootstrap();
})();
