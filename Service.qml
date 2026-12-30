pragma ComponentBehavior: Bound
import QtQuick
import Quickshell.Io
import qs.Commons as Commons
import "lib/Model.js" as Model

// Process-wide Omarchy service for dev.deusvult.vesper.
Item {
  id: root

  property var shell: null
  property var manifest: null
  property var settings: ({})

  property bool configuredNotifications: true
  property int configuredRefreshSeconds: 30

  readonly property string pluginId: (manifest && manifest.id) ? String(manifest.id) : "dev.deusvult.vesper"
  readonly property string pluginSourceDir: (manifest && manifest.__sourceDir) ? String(manifest.__sourceDir).trim() : ""
  readonly property string loadedPluginVersion: (manifest && manifest.version) ? String(manifest.version).trim() : ""
  readonly property string diskPluginVersion: Model.parseManifestVersion(diskManifestFile.text)
  readonly property string daemonVersion: (familyState && familyState.daemonVersion) ? String(familyState.daemonVersion).trim() : ""
  readonly property string clientVersion: (familyState && familyState.clientVersion) ? String(familyState.clientVersion).trim() : ""
  readonly property bool remoteHub: Boolean(familyState && familyState.remoteHub === true)
  readonly property string localPeerVersion: remoteHub ? clientVersion : daemonVersion
  readonly property string pluginVersion: loadedPluginVersion || localPeerVersion || daemonVersion
  readonly property string updateState: Model.pluginUpdateState(loadedPluginVersion, diskPluginVersion, daemonVersion, remoteHub, clientVersion)
  readonly property bool shellReloadRecommended: updateState === "reload_shell"
  readonly property bool pluginFilesOutdated: updateState === "update_plugin"
  readonly property string targetReloadVersion: (diskPluginVersion !== "" && Model.needsPluginReload(loadedPluginVersion, diskPluginVersion))
    ? diskPluginVersion
    : localPeerVersion
  readonly property var updateSummary: Model.buildUpdateSummary(familyState, loadedPluginVersion, diskPluginVersion)
  readonly property string latestReleaseVersion: (updateSummary && updateSummary.targetVersion)
    ? String(updateSummary.targetVersion)
    : ((familyState && familyState.releaseLatestVersion) ? String(familyState.releaseLatestVersion).trim() : "")
  readonly property string latestReleaseSource: (familyState && familyState.releaseSource) ? String(familyState.releaseSource).trim() : ""
  readonly property bool upstreamUpdateAvailable: Boolean(updateSummary && updateSummary.visible)
    && !shellReloadRecommended
    && !pluginFilesOutdated
  readonly property bool upstreamUpdateActionable: upstreamUpdateAvailable && Boolean(updateSummary && updateSummary.actionable)
  readonly property var barEntrySettings: Model.extractBarSettings(shell ? shell.barConfig : null, pluginId)
  readonly property bool notificationsEnabled: configuredNotifications
    && (!barEntrySettings || barEntrySettings.showNotifications !== false)
    && (!settings || settings.showNotifications !== false)

  property var familyState: Model.defaultState()
  // Whether a status has ever said whose account this is. Failed polls keep the last answer.
  readonly property bool accountKnown: familyState.managed || familyState.isAdmin || (familyState.daemonReachable && !familyState.errorMessage)
  // This computer's own vesperd decides whether this is a child's account. If so, the tray uses only that vesperd.
  // Otherwise it follows a parent's Hub sign-in. A failed answer changes neither.
  property bool childHere: false
  property bool accountChecked: false
  property var heldWatchLines: []
  // vesperd ends a blocked child's session if no report comes for two minutes, so report while the lock is on screen.
  property string lockReport: ""
  property var setupState: Model.defaultSetupState()
  property bool actionBusy: false
  property bool setupBusy: false
  property bool shellRestarting: false
  readonly property bool selfUpdating: selfUpdateProc.running
  property string notifiedReloadVersion: ""
  property string notifiedUpstreamVersion: ""
  property var lastToastAt: ({})
  property string actionStatus: ""
  property bool actionOk: false
  property int reconnectBackoffMs: 2000
  property bool refreshAgain: false
  property var waitingToasts: []
  property bool hasPiHarness: false
  property bool hasOmpHarness: false
  property string userHomeDir: ""
  property string lastAppliedLocalAiKey: ""
  property string lastLocalAiHostKey: ""
  property var localAiHost: Model.parseLocalAiHost("")
  readonly property bool localAiHostBusy: aiHostProc.running

  // Where this computer's Hub moved, also once this parent is signed in to the new one.
  property string hubMovedTo: ""
  // A parent took charge again with the sign-in window open, and may still finish signing in there.
  property bool signOutAgain: false

  signal statusUpdated(var nextState)
  signal requestSent(bool ok, string message)
  signal pinUnlockFinished(bool ok, string message)
  signal panelCommand(string action)

  Commons.WatchedFile {
    id: diskManifestFile
    path: root.pluginSourceDir !== "" ? (root.pluginSourceDir.replace(/\/$/, "") + "/manifest.json") : ""
  }

  Commons.WatchedFile {
    id: omarchyLocalAiStatusFile
    path: (root.userHomeDir !== "" && root.familyState && Model.isParentView(root.familyState) && root.familyState.localAiPublished)
      ? (root.userHomeDir.replace(/\/$/, "") + "/.local/state/omarchy/agent-local/status.json")
      : ""
    onTextChanged: {
      if (path !== "" && text !== "") localAiPublishDebounce.restart()
    }
  }

  // The installed vesperctl, and PATH only where Vesper is in neither place. exec keeps Quickshell its parent,
  // and a missing program exits with 127, which Quickshell would not report if it started vesperctl itself.
  readonly property string ctlLauncher: 'for d in /usr/bin /usr/local/bin; do [ -x "$d/vesperctl" ] && exec "$d/vesperctl" "$@"; done; exec vesperctl "$@"'

  function ctlArgs(extra, jsonMode, local) {
    var base = ["/bin/sh", "-c", root.ctlLauncher, "vesperctl"]
    if (local || root.childHere || !root.accountChecked) base.push("--local")
    if (jsonMode !== false) base.push("--json")
    return base.concat(extra)
  }

  function configure(notifications, refreshSecs) {
    configuredNotifications = notifications !== false
    configuredRefreshSeconds = Model.refreshInterval(refreshSecs)
  }

  function refresh() {
    if (statusProc.running) {
      // The running poll may have read the status before this change, so poll once more when it ends.
      refreshAgain = true
      return
    }
    refreshAgain = false
    runStatus(true)
  }

  function runStatus(local) {
    statusProc.local = local
    statusProc.command = ctlArgs(["status"], true, local)
    statusTimeout.restart()
    statusProc.running = true
  }

  // This account signed in to another Hub, or out of it.
  function followHub() {
    root.refreshSetup()
    root.reconnectBackoffMs = 120
    watchProc.running = false
  }

  function signOut() {
    logoutProc.command = ctlArgs(["logout"])
    logoutProc.running = true
  }

  // Returns whether the answer is about this account, rather than a reason to ask the Hub.
  function checkAccount(answer) {
    const wasLocal = root.childHere || !root.accountChecked
    if (!answer.errorMessage) {
      const isChild = answer.managed && !Model.isParentView(answer)
      // This computer's vesperd looked this account up and no longer has it: a parent removed the child from Vesper. The
      // answer can be about other children, and a blocked one would keep the lock screen up here.
      if (root.childHere && !isChild) {
        root.familyState = Model.defaultState()
        root.hideOverlay()
      }
      root.childHere = isChild
      // A parent took charge again here, so this account no longer belongs with the other Hub.
      if (root.hubMovedTo !== "" && answer.managed) {
        root.signOut()
        root.signOutAgain = signInProc.running
      }
      root.hubMovedTo = answer.movedTo
    }
    root.accountChecked = true
    if (root.childHere !== wasLocal && watchProc.running) {
      root.reconnectBackoffMs = 120
      watchProc.running = false
    }
    return root.childHere
  }

  function runSetup(kind, extra, markBusy) {
    if (setupProc.running) return false
    if (markBusy) setupBusy = true
    setupProc.actionKind = kind
    setupProc.command = ctlArgs(extra)
    setupTimeout.restart()
    setupProc.running = true
    return true
  }

  function refreshSetup() { return runSetup("status", ["setup", "status"], false) }

  function enableTailscaleServe() {
    return runSetup("tailscale", ["setup", "tailscale", "--https-port", "8443"], true)
  }

  function claimOwnerAndSetup(enableTailscale) {
    var args = ["setup", "claim-owner", "--https-port", "8443"]
    if (enableTailscale) args.push("--enable-tailscale")
    return runSetup("claim", args, true)
  }

  // Signing in shows a code and may ask for a password, so it runs in a terminal.
  function signInAsParent() {
    if (parentSignInProc.running) return false
    parentSignInProc.running = true
    return true
  }

  function openDashboard(route) {
    if (openProc.running) return false
    const cleanRoute = typeof route === "string" ? route.trim().replace(/^#?\/?/, "") : ""
    const safeRoute = /^[A-Za-z0-9\/_-]{1,96}$/.test(cleanRoute) ? cleanRoute : ""
    const fallback = (setupState && Model.isSafeHttpsUrl(setupState.serveUrl))
      ? (safeRoute ? (setupState.serveUrl.split("#")[0] + "#" + safeRoute) : setupState.serveUrl)
      : ""
    openProc.fallbackUrl = fallback
    openProc.usedFallback = false
    openProc.command = safeRoute ? ["env", "vesper-console", safeRoute] : ["env", "vesper-console"]
    openProc.running = true
    return true
  }

  function openOldHub() {
    if (openProc.running) return false
    openProc.fallbackUrl = ""
    openProc.command = ["env", "vesper-console", "--local", "overview"]
    openProc.running = true
    return true
  }

  // Signing in shows a code to compare, so it runs in a terminal.
  function signInToHub() {
    if (signInProc.running) return false
    signInProc.command = ["omarchy-launch-floating-terminal-with-presentation", "vesperctl login"]
    signInProc.running = true
    return true
  }

  function restartOmarchyShell() {
    if (shellRestartProc.running || root.shellRestarting) return false
    root.shellRestarting = true
    shellRestartTimeout.restart()
    shellRestartProc.command = ["systemd-run", "--user", "--no-block", "--collect", "omarchy-restart-shell"]
    shellRestartProc.running = true
    return true
  }

  function summonOverlay(payloadObj) {
    if (!root.shell || typeof root.shell.summon !== "function") return false
    const about = payloadObj || ({})
    // Anything else shown in its place, above all the lock screen, must not close because an app is allowed.
    root.pausedApp = about.appKey && (about.mode === "app_blocked" || about.mode === "request") ? { key: about.appKey, label: about.appLabel, seen: false } : null
    root.shell.summon(root.pluginId, JSON.stringify(payloadObj || ({ mode: "status" })))
    return true
  }

  // vesperd announces a lockout once, so every status asks for the lock screen too. An open one stays as it is.
  function checkLockScreen() {
    const s = root.familyState
    if (!s.daemonReachable || Model.isParentView(s) || !s.managed || s.allowed) return
    summonOverlay({ mode: "lock", reason: s.lockReason, message: Model.lockMessage(s), graceSecs: 0, enforced: true, onlyIfClosed: true })
  }

  // The overlay says "shown" while its lock screen is really on display, else what is missing. For a blocked child only.
  function setLockReport(report) {
    if (Model.isParentView(root.familyState)) report = ""
    if (report === root.lockReport) return
    root.lockReport = report
    if (report) { lockReportedAt = Date.now(); reportLockScreen(); lockReportTimer.restart() }
    else lockReportTimer.stop()
  }

  // Goes only to this computer's vesperd. An older vesperctl rejects it, which is harmless: vesperd never marked the child.
  // After a sleep the clock has jumped ahead, and the overlay checks the lock screen again before it counts.
  property double lockReportedAt: 0
  function reportLockScreen() {
    const woke = Date.now() - lockReportedAt > 25000
    lockReportedAt = Date.now()
    if (woke) return
    // "shown" stops a report that hangs, or that was sent before the lock screen was back. A reason waits for it.
    lockReportAgain = lockReportProc.running
    if (lockReportAgain) { if (lockReport === "shown") lockReportProc.signal(9); return }
    lockReportProc.command = ctlArgs(["lock-screen"].concat(lockReport === "shown" ? "shown" : ["waiting", lockReport]))
    lockReportProc.running = true
  }

  // Tells this computer's vesperd which tray a child is running. An older vesperctl rejects it, which is harmless.
  function reportVersion() {
    if (versionReportProc.running) { versionReportProc.signal(9); return }
    versionReportProc.command = ctlArgs(["tray-running", root.loadedPluginVersion])
    versionReportProc.running = true
  }

  // The game, app or website that the box on the screen is about: "is paused", or a request from the tray. Once a status
  // has shown it paused, the first one that allows it again closes the box.
  property var pausedApp: null
  onStatusUpdated: function(state) {
    const paused = root.pausedApp
    if (!paused) return
    const open = state.activeAppLimits.concat(state.requestableGames).some(a => a.allowedNow && (a.label === paused.label || a.appKey === paused.key))
    if (!open) paused.seen = true
    else if (paused.seen && state.allowed) {
      root.pausedApp = null
      hideOverlay()
    }
  }

  function hideOverlay() {
    if (!root.shell || typeof root.shell.hide !== "function") return false
    root.shell.hide(root.pluginId)
    return true
  }

  function isForCurrentChild(evt) {
    if (!evt || !evt.username) return true
    if (!root.familyState || !root.familyState.username) return true
    return evt.username === root.familyState.username
  }

  function sendNotification(summary, body, urgency, replaceTag) {
    if (!root.notificationsEnabled) return
    var safeSummary = Model.sanitizePlainText(summary, 96)
    if (!safeSummary) return
    var safeBody = Model.sanitizePlainText(body, 200)
    var safeUrgency = (urgency === "critical" || urgency === "low") ? urgency : "normal"
    var rawTag = typeof replaceTag === "string" ? replaceTag.trim().toLowerCase().replace(/[^a-z0-9_-]/g, "") : ""
    var dedupeKey = (rawTag || "default") + "|" + safeSummary + "|" + safeBody
    var nowMs = Date.now()
    if (root.lastToastAt && root.lastToastAt[dedupeKey] && (nowMs - root.lastToastAt[dedupeKey]) < 30000) {
      return
    }
    var nextCache = Object.assign({}, root.lastToastAt || ({}))
    nextCache[dedupeKey] = nowMs
    root.lastToastAt = nextCache
    // Under a fullscreen window and in Do Not Disturb, Omarchy shows only what has its own name. The one warning
    // before a child's time runs out must be seen there too.
    var cmd = ["notify-send", "-a", rawTag === "countdown" ? "omarchy-action" : "Vesper", "-u", safeUrgency]
    if (safeUrgency !== "critical") {
      cmd.push("-t", "6000")
    }
    if (rawTag !== "") {
      cmd.push("-h", "string:x-canonical-private-synchronous:vesper-" + rawTag)
    }
    cmd.push("--", safeSummary, safeBody)
    root.waitingToasts.push(cmd)
    showNextToast()
  }

  function showNextToast() {
    if (notifyProc.running || root.waitingToasts.length === 0) return
    notifyProc.command = root.waitingToasts.shift()
    notifyProc.running = true
  }

  function reportAction(ok, message) {
    actionOk = ok
    actionStatus = message
    requestSent(ok, message)
  }

  function reportPin(ok, message) {
    actionOk = ok
    actionStatus = message
    pinUnlockFinished(ok, message)
  }

  function runAction(kind, extra) {
    if (actionProc.running) return false
    actionBusy = true
    actionStatus = ""
    actionOk = false
    actionProc.actionKind = kind
    actionProc.command = ctlArgs(extra)
    actionTimeout.restart()
    actionProc.running = true
    return true
  }

  function submitTimeRequest(minutes, kind, note, target) {
    var safeKind = (kind === "downtime-bypass" || kind === "unlock-app") ? kind : "more-time"
    // --option=value, because a separate value that starts with "-" is read as an option.
    var args = ["requests", "submit", String(Model.clampMinutes(minutes)), "--kind", safeKind]
    var safeTarget = Model.sanitizePlainText(target || "", 96)
    var safeNote = Model.sanitizePlainText(note || "", Model.MAX_NOTE_LEN)
    if (safeTarget) args.push("--target=" + safeTarget)
    if (safeNote) args.push("--note=" + safeNote)
    return runAction("request", args)
  }

  function submitAdminGrant(username, minutes, kind) {
    let safeUser = Model.sanitizePlainText(username || "", 64)
    if (!safeUser) return false
    let safeKind = (kind === "downtime-bypass" || kind === "app-unlock" || kind === "app-time") ? kind : "screen-time"
    return runAction("grant", ["grant", safeUser, String(Model.clampMinutes(minutes)), "--kind", safeKind, "--reason", "Granted from Omarchy bar"])
  }

  function redeemTimeBank(minutes) {
    return runAction("redeem", ["bank", "redeem", String(Model.clampMinutes(minutes))])
  }

  function acceptPairChallenge() {
    return runAction("pair_accept", ["setup", "pair-accept"])
  }

  function rejectPairChallenge() {
    return runAction("pair_reject", ["setup", "pair-reject"])
  }

  function approveRequest(requestId) {
    if (!Model.isValidRequestId(requestId)) return false
    return runAction("approve_request", ["requests", "approve", String(requestId).trim()])
  }

  function denyRequest(requestId) {
    if (!Model.isValidRequestId(requestId)) return false
    return runAction("deny_request", ["requests", "deny", String(requestId).trim()])
  }

  function pauseFamily(minutes, reason) {
    var args = ["pause"]
    var mins = Math.round(Number(minutes) || 0)
    if (mins > 0) { args.push("--minutes"); args.push(String(Math.min(1440, mins))) }
    var safeReason = Model.sanitizePlainText(reason || "", 48)
    if (safeReason) args.push("--reason=" + safeReason)
    return runAction("pause", args)
  }

  function resumeFamily() { return runAction("resume", ["resume"]) }

  // The Hub only updates its own Spokes, so a parent PC signed in to a remote Hub updates itself.
  function updateNow() {
    const summary = root.updateSummary
    if (!summary || !summary.canUpdateNow) return
    if (summary.updatableDevices.length > 0) runAction("update_all", ["maint", "update-all"])
    if (summary.localBehind) updateThisPc()
  }

  function updateThisPc() {
    if (selfUpdateProc.running) return
    // Through env, so a missing helper exits with an error instead of failing silently.
    selfUpdateProc.command = ["env", "vesper-self-update"]
    selfUpdateProc.running = true
    // The open popout would hold the keyboard that a password prompt needs.
    root.panelCommand("close")
  }

  function probeLocalAiHarnesses() {
    if (aiHarnessProc.running) return
    aiHarnessProc.command = ctlArgs(["ai", "harnesses"], true)
    aiHarnessProc.running = true
  }

  function applyLocalAi() {
    if (aiApplyProc.running) return
    aiApplyProc.command = ctlArgs(["ai", "apply", "--quiet"], false)
    aiApplyTimeout.restart()
    aiApplyProc.running = true
  }

  function publishLocalAiHost() {
    if (aiPublishProc.running) return
    aiPublishProc.command = ctlArgs(["ai", "publish", "--quiet", "--if-published-host"], false)
    aiPublishTimeout.restart()
    aiPublishProc.running = true
  }

  // Does nothing on a computer without the model, or when another computer already shares one.
  // Tailscale lets only an administrator name the user who may share, so allowing it asks for the password once.
  function hostLocalAi(allowSharing) {
    if (aiHostProc.running) { aiHostProc.again = true; return }
    aiHostProc.command = ctlArgs(allowSharing ? ["ai", "host", "--allow-sharing"] : ["ai", "host"])
    aiHostTimeout.restart()
    aiHostProc.running = true
    if (allowSharing) root.panelCommand("close")
  }

  function launchLocalAi(host, recipe, harness) {
    var safeHost = Model.sanitizePlainText(host || "", 64)
    var safeRecipe = Model.sanitizePlainText(recipe || "", 128)
    if (!safeHost || !safeRecipe || aiLaunchProc.running) return false
    var h = (harness === "pi" || harness === "omp") ? harness : "auto"
    aiLaunchProc.command = ctlArgs(["ai", "launch", safeHost + "/" + safeRecipe, "--harness", h])
    aiLaunchProc.running = true
    return true
  }

  function submitPinUnlock(pin, grantMins, targetUser, targetApp) {
    if (pinProc.running) return false
    if (!Model.validatePinInput(pin)) {
      reportPin(false, "PIN must be 4-32 characters")
      return false
    }
    let args = ["pin", "unlock", "--minutes", String(Model.clampMinutes(grantMins))]
    let safeUser = Model.sanitizePlainText(targetUser || "", 64)
    if (safeUser && root.familyState && root.familyState.isAdmin && !root.familyState.callerIsChild) {
      args.push("--user=" + safeUser)
    }
    let safeTarget = Model.sanitizePlainText(targetApp || "", 96)
    if (safeTarget) {
      args.push("--target=" + safeTarget)
    }
    actionBusy = true; actionStatus = ""; actionOk = false
    pinProc.lastStderr = ""
    pinProc.pendingPin = String(pin).trim()
    pinProc.stdinEnabled = true
    pinProc.command = ctlArgs(args)
    pinTimeout.restart()
    pinProc.running = true
    return true
  }

  // While a PIN box is open on a child's desktop, vesperd reads the PIN and says how many digits there are.
  property string pinBox: ""       // "starting", "reading", or how it ended
  property int pinBoxDigits: 0

  function openPinBox(grantMins, targetApp) {
    if (pinBoxProc.running) return
    pinBox = "starting"
    pinBoxDigits = 0
    var args = ["pin", "enter", "--minutes", String(Model.clampMinutes(grantMins))]
    var app = Model.sanitizePlainText(targetApp || "", 96)
    pinBoxProc.command = ctlArgs(app ? args.concat("--target=" + app) : args, false, true)
    pinBoxProc.running = true
  }

  function tellPinBox(wish) { if (pinBoxProc.running) pinBoxProc.write(wish + "\n") }
  function closePinBox() { pinBoxProc.running = false }
  signal pinKeyPressed()

  function readPinBox(line) {
    var answer = Model.parsePinBox(line)
    if (answer.done) {
      reportPin(true, "Session unlocked")
      hideOverlay()
      refresh()
    } else if (answer.error !== "") {
      reportPin(false, answer.error)
      if (!answer.again) pinBox = "failed"
    } else {
      // After the first answer, vesperd says it for each key.
      if (answer.state === "reading" && pinBox === "reading") pinKeyPressed()
      pinBoxDigits = answer.digits
      pinBox = answer.state
    }
  }

  Process {
    id: pinBoxProc
    objectName: "pinBoxProc"
    stdinEnabled: true
    stdout: SplitParser { onRead: function(line) { root.readPinBox(line) } }
    onExited: {
      root.pinBoxDigits = 0
      if (root.pinBox === "starting" || root.pinBox === "reading") root.pinBox = "unavailable"
    }
  }

  // Tells a parent about a request once, whether its event or a status poll brings it first. Events sent while the
  // watch is starting or reconnecting are lost, so the poll makes up for them.
  property var notifiedRequests: ({})
  function notifyRequest(req) {
    if (req.id && root.notifiedRequests[req.id]) return
    if (req.id) root.notifiedRequests[req.id] = true
    const kid = Model.listOf(root.familyState.children).find(k => k && k.username === req.username && k.displayName)
    const who = kid ? kid.displayName : (req.username || "Child")
    const ask = req.kind === "unlock_app" && req.target
      ? ("to unlock " + Model.formatAppTarget(req.target, root.familyState) + " (+" + req.requestedMins + "m)")
      : (req.kind === "downtime_bypass"
        ? ("for +" + req.requestedMins + "m during downtime")
        : ("for +" + req.requestedMins + "m"))
    const body = who + " asked " + ask + (req.note ? (" — \"" + req.note + "\"") : "")
    sendNotification("Vesper Time Request", body, "normal", "request")
  }

  function handleWatchLine(line) {
    var evt = Model.parseEventLine(line)
    if (!evt) return
    if (evt.username && !root.accountKnown) {
      // Parents receive every child's events, so wait to learn whose screen this is.
      root.heldWatchLines.push(line)
      refresh()
      return
    }
    const isParent = Model.isParentView(root.familyState)
    if (evt.event === "warning") {
      // Keep kid toasts calm: only a single 5-minute heads-up before a lock or an app's limit (normal, auto-expiring).
      // 15m/1m countdowns live silently in the bar and popout.
      if (!isParent && isForCurrentChild(evt) && evt.level === "five_min") {
        sendNotification("Vesper", evt.message, "normal", "countdown")
      }
      refresh()
    } else if (evt.event === "app_warning") {
      if (!isParent && isForCurrentChild(evt) && evt.level === "five_min") {
        sendNotification(Math.ceil(evt.remainingSecs / 60) + " minutes left for " + evt.appLabel, "Save now. It closes when the time is up.", "normal", "countdown")
      }
      if (isParent || isForCurrentChild(evt)) refresh()
    } else if (evt.event === "app_blocked") {
      if (!isParent && isForCurrentChild(evt)) {
        summonOverlay({ mode: "app_blocked", appKey: evt.appKey, appLabel: evt.appLabel, reason: evt.reason, message: evt.message, graceSecs: 0, enforced: false })
      }
      refresh()
    } else if (evt.event === "lock_overlay") {
      if (!isParent && isForCurrentChild(evt)) {
        summonOverlay({ mode: "lock", reason: evt.reason, message: evt.message, graceSecs: evt.graceSecs, logsOut: evt.logsOut, enforced: true })
      }
      refresh()
    } else if (evt.event === "security_alert") {
      if (isParent && evt.message) {
        sendNotification("Vesper Security Alert", evt.message, "critical", "security")
      }
      refresh()
    } else if (evt.event === "sign_ins_changed") {
      if (isParent && evt.computer) sendNotification("Vesper Parent Sign-In", evt.computer + " wants to manage Vesper. Open Vesper to compare the code and allow it.", "normal", "security")
    } else if (evt.event === "request_created") {
      if (isParent) notifyRequest({ id: evt.requestId, username: evt.username, kind: evt.requestKind, target: evt.requestTarget, requestedMins: evt.requestMins, note: evt.requestNote })
      refresh()
    } else if (evt.event === "status_changed" || evt.event === "request_resolved" || evt.event === "remote_session_changed") {
      refresh()
    } else if (evt.event === "pair_code_requested") {
      if (evt.pairCode) {
        let hub = evt.hubName || "Vesper Hub"
        summonOverlay({ mode: "pair_request", pairCode: evt.pairCode, hubName: hub, enforced: false })
      }
      refreshSetup()
    } else if (evt.event === "unclaimed_devices_changed") {
      if (root.setupState && root.setupState.pairEligible && !root.setupState.ownerClaimed) {
        hideOverlay()
      }
      refresh()
      refreshSetup()
    } else if (evt.event === "release_checked" || evt.event === "maint_job_updated") {
      if (isParent) refresh()
    } else if (evt.event === "local_ai_changed") {
      if (!isParent) {
        root.lastAppliedLocalAiKey = ""
        root.applyLocalAi()
      }
      refresh()
    }
  }

  function statusFailed(failed) {
    root.familyState = root.accountKnown
      ? Object.assign({}, root.familyState, { daemonReachable: false, errorMessage: failed.errorMessage })
      : failed
    root.statusUpdated(root.familyState)
  }

  function startWatch() {
    if (watchProc.running) return
    watchProc.command = ctlArgs(["watch"], false)
    watchProc.running = true
  }

  Component.onCompleted: { refresh(); startWatch(); probeLocalAiHarnesses() }
  Component.onDestruction: {
    for (const p of [watchProc, statusProc, setupProc, actionProc, pinProc, pinBoxProc, aiApplyProc, aiPublishProc, aiHostProc, aiHarnessProc, aiLaunchProc]) {
      if (p.running) p.running = false
    }
  }

  Process {
    id: statusProc
    objectName: "statusProc"
    property bool local: false
    stdout: StdioCollector {
      onStreamFinished: {
        statusTimeout.stop()
        let next = Model.parseStatusResponse(this.text)
        if (statusProc.local && !root.checkAccount(next)) return
        let wasBlocked = root.familyState && root.familyState.managed && !root.familyState.allowed
        if (root.pluginSourceDir !== "") diskManifestFile.reread()
        if (next.errorMessage) { root.statusFailed(next); return }
        const hubChanged = root.accountKnown && next.remoteHub !== root.familyState.remoteHub
        root.familyState = next
        if (hubChanged) root.followHub()
        root.statusUpdated(next)
        if (Model.isParentView(next)) {
          next.pendingRequestItems.forEach(root.notifyRequest)
          if (root.shellReloadRecommended && Model.needsPluginReload(root.loadedPluginVersion, root.targetReloadVersion)
              && root.targetReloadVersion !== "" && root.targetReloadVersion !== root.notifiedReloadVersion) {
            root.notifiedReloadVersion = root.targetReloadVersion
            root.sendNotification(
              "Vesper updated to v" + root.targetReloadVersion,
              "Open Vesper in the bar and click Restart Omarchy Shell to load the new tray UI.",
              "normal",
              "update"
            )
          } else if (root.upstreamUpdateAvailable
              && root.updateSummary && root.updateSummary.signature !== ""
              && root.updateSummary.signature !== root.notifiedUpstreamVersion) {
            root.notifiedUpstreamVersion = root.updateSummary.signature
            root.sendNotification(
              root.updateSummary.notificationTitle || ("Vesper v" + root.latestReleaseVersion + " available"),
              root.updateSummary.notificationBody || "Open Vesper in the bar for details.",
              "normal",
              "update"
            )
          }
          // Until it has an owner, a sign-in or a Hub's move can change what this computer is.
          if (next.daemonReachable && !root.setupState.ownerClaimed) root.refreshSetup()
          if (next.daemonReachable) {
            const hostKey = next.localAiWanted ? (next.localAiPublished ? "published" : "wanted") : ""
            if (hostKey !== root.lastLocalAiHostKey) {
              root.lastLocalAiHostKey = hostKey
              root.hostLocalAi(false)
            }
          }
        } else {
          if (wasBlocked && next.managed && next.allowed) {
            root.hideOverlay()
          }
          if (next.daemonReachable && next.managed) {
            var ai = next.localAi || Model.defaultLocalAi()
            var aiKey = (ai.enabled ? "1" : "0") + ":" + ai.host + ":" + ai.revision + ":" + ai.models.length + ":" + ai.preferredHarness + ":" + (ai.ompAutoApprove ? "1" : "0")
            if (aiKey !== root.lastAppliedLocalAiKey) {
              root.lastAppliedLocalAiKey = aiKey
              root.applyLocalAi()
            }
          }
        }
      }
    }
    onExited: function(exitCode) {
      statusTimeout.stop()
      if (statusProc.local && !root.childHere) {
        root.accountChecked = true
        root.runStatus(false)
        return
      }
      if (exitCode !== 0 && !root.familyState.daemonReachable) {
        let offline = Model.defaultState()
        offline.errorMessage = "vesperd unreachable"
        root.statusFailed(offline)
      }
      if (root.accountKnown) {
        for (const held of root.heldWatchLines.splice(0)) root.handleWatchLine(held)
      }
      if (root.refreshAgain && !statusProc.running) root.refresh()
      // While another poll runs, this one may be from before a parent's PIN.
      if (!statusProc.running) checkLockScreen()
    }
  }

  // Longer than the 15s vesperctl gives a remote Hub.
  Timer { id: statusTimeout; interval: 16000; onTriggered: { if (statusProc.running) statusProc.signal(9) } }

  Process {
    id: watchProc
    objectName: "watchProc"
    stdout: SplitParser { onRead: function(data) { root.reconnectBackoffMs = 2000; root.handleWatchLine(data) } }
    onExited: {
      reconnectTimer.interval = root.reconnectBackoffMs
      root.reconnectBackoffMs = Math.min(60000, root.reconnectBackoffMs * 2)
      reconnectTimer.restart()
    }
  }

  Timer { id: reconnectTimer; interval: 2000; onTriggered: root.startWatch() }
  Timer { id: fallbackPollTimer; interval: root.configuredRefreshSeconds * 1000; running: true; repeat: true; onTriggered: root.refresh() }
  Timer { id: lockReportTimer; objectName: "lockReportTimer"; interval: 15000; repeat: true; onTriggered: root.reportLockScreen() }
  Timer {
    id: versionReportTimer
    objectName: "versionReportTimer"
    interval: 300000
    repeat: true
    triggeredOnStart: true
    running: root.childHere && root.loadedPluginVersion !== ""
    onTriggered: root.reportVersion()
  }
  // The outcome of these reports does not matter to the tray.
  Process { id: versionReportProc; objectName: "versionReportProc" }
  property bool lockReportAgain: false
  Process {
    id: lockReportProc
    objectName: "lockReportProc"
    onExited: if (root.lockReportAgain && root.lockReport) root.reportLockScreen()
  }

  Process {
    id: actionProc
    objectName: "actionProc"
    property string actionKind: ""
    stdout: StdioCollector {
      onStreamFinished: {
        if (!root.actionBusy) return // Timed out, and already reported.
        actionTimeout.stop()
        root.actionBusy = false
        var ok = false, msg = "Request failed"
        try {
          let parsed = JSON.parse(this.text || "{}")
          if (parsed && parsed.type === "ok") {
            ok = true
            const okMsgs = { grant: "Time granted", approve_request: "Request approved", deny_request: "Request denied", pause: "All kids paused", resume: "All kids resumed", redeem: "Redeemed from time bank", pair_accept: "Accepted pairing — connecting…", pair_reject: "Pairing declined", update_all: "Update queued — Vesper will restart when finished" }
            if (actionProc.actionKind === "update_all" && parsed.data && parsed.data.kind === "maint_batch" && parsed.data.payload && Array.isArray(parsed.data.payload.jobs)) {
              const jobs = parsed.data.payload.jobs
              const jobCount = jobs.length
              msg = jobCount === 0
                ? "No online machines needed an update"
                : (jobCount === 1 && jobs[0] && jobs[0].device_name
                  ? ("Update queued on " + Model.sanitizePlainText(jobs[0].device_name, 48))
                  : (jobCount > 1 ? ("Update queued on " + jobCount + " machines") : okMsgs.update_all))
            } else {
              msg = okMsgs[actionProc.actionKind] || "Request sent"
            }
            if (actionProc.actionKind === "pair_accept" || actionProc.actionKind === "pair_reject") {
              root.hideOverlay()
              root.refreshSetup()
            }
          } else if (parsed && parsed.message) {
            msg = Model.sanitizePlainText(parsed.message, 160)
          }
        } catch (e) { msg = "Unexpected daemon response" }
        root.reportAction(ok, msg)
        root.refresh()
      }
    }
    onExited: function(exitCode) {
      actionTimeout.stop()
      if (root.actionBusy) {
        root.actionBusy = false
        if (exitCode !== 0) root.reportAction(false, "Request failed")
      }
    }
  }

  Timer {
    id: actionTimeout; objectName: "actionTimeout"; interval: 16000 // Like statusTimeout: giving up early invites granting twice.
    onTriggered: {
      root.actionBusy = false
      if (actionProc.running) actionProc.signal(9)
      root.reportAction(false, "Request timed out")
    }
  }

  Process {
    id: pinProc
    objectName: "pinProc"
    property string pendingPin: ""
    property string lastStderr: ""
    stdinEnabled: true
    onStarted: {
      var secret = pendingPin; pendingPin = ""
      if (secret.length > 0) pinProc.write(secret + "\n")
      pinProc.stdinEnabled = false
    }
    stdout: StdioCollector {
      onStreamFinished: {
        var raw = (this.text || "").trim()
        if (raw.length === 0) return
        pinTimeout.stop(); pinProc.pendingPin = ""; root.actionBusy = false
        var ok = false, msg = "Incorrect parent PIN"
        try {
          let parsed = JSON.parse(raw)
          if (parsed && parsed.type === "ok") { ok = true; msg = "Session unlocked" }
          else if (parsed && parsed.message) { msg = Model.sanitizePlainText(parsed.message, 160) }
        } catch (e) { msg = "Unable to verify PIN" }
        root.reportPin(ok, msg)
        if (ok) { root.hideOverlay(); root.refresh() }
      }
    }
    stderr: StdioCollector {
      onStreamFinished: {
        pinProc.lastStderr = Model.sanitizePlainText(this.text || "", 160)
      }
    }
    onExited: function(exitCode) {
      pinTimeout.stop(); pinProc.pendingPin = ""; pinProc.stdinEnabled = true
      if (root.actionBusy) {
        root.actionBusy = false
        root.reportPin(false, pinProc.lastStderr || "Unable to verify PIN")
      }
    }
  }

  Timer {
    id: pinTimeout; interval: 16000
    onTriggered: {
      pinProc.pendingPin = ""; root.actionBusy = false
      if (pinProc.running) pinProc.signal(9)
      root.reportPin(false, "PIN verification timed out")
    }
  }

  Process {
    id: setupProc
    objectName: "setupProc"
    property string actionKind: "status"
    stdout: StdioCollector {
      onStreamFinished: {
        setupTimeout.stop(); root.setupBusy = false
        let next = Model.parseSetupResponse(this.text)
        let isAction = setupProc.actionKind === "tailscale" || setupProc.actionKind === "claim"
        if (next.loaded) {
          root.setupState = next
          if (isAction) {
            let msg = setupProc.actionKind === "claim"
              ? ("Owner set: " + next.ownerDisplayName)
              : (next.serveUrl ? ("Tailscale PWA ready: " + next.serveUrl) : "Tailscale Serve configured")
            root.requestSent(true, msg)
            if (next.serveUrl) root.openDashboard()
          }
        } else if (isAction) {
          root.requestSent(false, next.errorMessage || "Setup failed")
        }
      }
    }
    onExited: function(exitCode) {
      setupTimeout.stop()
      if (root.setupBusy) {
        root.setupBusy = false
        if (exitCode !== 0 && (setupProc.actionKind === "tailscale" || setupProc.actionKind === "claim")) {
          root.requestSent(false, "Setup failed")
        }
      }
    }
  }

  Timer { id: setupTimeout; interval: 8000; onTriggered: { root.setupBusy = false; if (setupProc.running) setupProc.signal(9) } }

  Process {
    id: parentSignInProc
    objectName: "parentSignInProc"
    command: ["omarchy-launch-floating-terminal-with-presentation", "vesperctl setup parent"]
  }

  Process {
    id: openProc
    objectName: "openProc"
    property string fallbackUrl: ""
    property bool usedFallback: false
    onExited: function(exitCode) {
      if (exitCode !== 0 && !usedFallback && Model.isSafeHttpsUrl(fallbackUrl)) {
        usedFallback = true
        openProc.command = ["xdg-open", fallbackUrl]
        openProc.running = true
      }
    }
  }

  Process {
    id: signInProc
    objectName: "signInProc"
    onExited: {
      if (root.signOutAgain && root.hubMovedTo === "") root.signOut()
      root.signOutAgain = false
      root.refresh()
    }
  }
  Process { id: logoutProc; objectName: "logoutProc"; onExited: root.refresh() } // The terminal above may still be open.

  // runningChanged, unlike exited, also fires when notify-send can't start.
  Process { id: notifyProc; objectName: "notifyProc"; onRunningChanged: root.showNextToast() }

  Process {
    id: aiHarnessProc
    stdout: StdioCollector {
      onStreamFinished: {
        try {
          var parsed = JSON.parse(this.text || "{}")
          if (parsed && typeof parsed === "object") {
            root.hasPiHarness = parsed.pi === true
            root.hasOmpHarness = parsed.omp === true
            if (typeof parsed.home === "string" && parsed.home.trim() !== "") {
              root.userHomeDir = parsed.home.trim()
            }
          }
        } catch (e) {}
      }
    }
  }

  Process {
    id: aiApplyProc
    onExited: { aiApplyTimeout.stop() }
  }
  Timer { id: aiApplyTimeout; interval: 8000; onTriggered: { if (aiApplyProc.running) aiApplyProc.signal(9) } }

  // The popout closes on click, so a failed launch explains itself in a notification.
  Process {
    id: aiLaunchProc
    objectName: "aiLaunchProc"
    stderr: StdioCollector { id: aiLaunchErr }
    onExited: function(exitCode) {
      if (exitCode === 0) return
      const why = String(aiLaunchErr.text || "").trim().replace(/^vesperctl: /, "")
      root.sendNotification("Could not open the AI model", why || "Try again in a moment", "normal", "local-ai")
    }
  }

  Timer { id: localAiPublishDebounce; interval: 1500; onTriggered: root.publishLocalAiHost() }
  Process {
    id: aiPublishProc
    objectName: "aiPublishProc"
    onExited: { aiPublishTimeout.stop() }
  }
  Timer { id: aiPublishTimeout; interval: 15000; onTriggered: { if (aiPublishProc.running) aiPublishProc.signal(9) } }

  Process {
    id: aiHostProc
    objectName: "aiHostProc"
    property bool again: false
    stdout: StdioCollector { id: aiHostOut }
    onExited: function(exitCode) {
      aiHostTimeout.stop()
      if (exitCode === 0) root.localAiHost = Model.parseLocalAiHost(aiHostOut.text)
      if (again) { again = false; root.hostLocalAi(false) }
      // Tailscale may still be starting after sign-in.
      else if (root.lastLocalAiHostKey !== "" && (exitCode !== 0 || root.localAiHost.problem !== "")) aiHostRetry.restart()
    }
  }
  Timer { id: aiHostRetry; interval: 120000; onTriggered: if (root.lastLocalAiHostKey !== "") root.hostLocalAi(false) }
  // Loading a large model takes minutes.
  Timer { id: aiHostTimeout; interval: 1200000; onTriggered: { if (aiHostProc.running) aiHostProc.signal(9) } }

  Timer {
    id: shellRestartTimeout
    interval: 20000
    onTriggered: root.shellRestarting = false
  }

  Process {
    id: shellRestartProc
    onExited: function(exitCode) {
      if (exitCode !== 0) {
        shellRestartTimeout.stop()
        root.shellRestarting = false
        root.reportAction(false, "Could not restart Omarchy shell")
      }
    }
  }

  // Updates only the Vesper package. Its last line of output says what happened.
  Process {
    id: selfUpdateProc
    objectName: "selfUpdateProc"
    stdout: StdioCollector { id: selfUpdateOut }
    stderr: StdioCollector { id: selfUpdateErr }
    onExited: function(exitCode) {
      const output = (exitCode === 0 ? selfUpdateOut.text : selfUpdateErr.text).trim().split("\n")
      root.reportAction(exitCode === 0, Model.sanitizePlainText(output[output.length - 1], 200)
        || (exitCode === 0 ? "Vesper is up to date" : "Could not update Vesper on this PC"))
      if (root.actionOk && root.actionStatus.startsWith("Vesper updated ")) {
        // Load the tray that was just installed.
        root.restartOmarchyShell()
      } else if (root.actionOk) {
        // A release can be announced shortly before its package can be downloaded.
        root.sendNotification("No Vesper update to install yet", "The new version can't be downloaded yet. Try again later.", "normal", "update")
      } else if (exitCode !== 126) { // 126: the parent cancelled the password prompt.
        root.sendNotification("Vesper was not updated", root.actionStatus, "critical", "update")
      }
    }
  }

  Commons.ShellIpc {
    enabled: true
    target: root.pluginId
    function refresh(): void { root.refresh() }
    function status(): string { return JSON.stringify(root.familyState) }
    function versionInfo(): string {
      return JSON.stringify({
        loadedPluginVersion: root.loadedPluginVersion,
        diskPluginVersion: root.diskPluginVersion,
        daemonVersion: root.daemonVersion,
        updateState: root.updateState,
        shellReloadRecommended: root.shellReloadRecommended,
        pluginFilesOutdated: root.pluginFilesOutdated,
        upstreamUpdateAvailable: root.upstreamUpdateAvailable,
        latestReleaseVersion: root.latestReleaseVersion
      })
    }
    function openPanel(): void { root.panelCommand("open") }
    function closePanel(): void { root.panelCommand("close") }
    function togglePanel(): void { root.panelCommand("toggle") }
    function showOverlay(): void { root.summonOverlay({ mode: "pin", targetUser: root.familyState ? root.familyState.username : "", enforced: false }) }
    function hideOverlay(): void { root.hideOverlay() }
  }
}
