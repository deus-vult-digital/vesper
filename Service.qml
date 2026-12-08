pragma ComponentBehavior: Bound
import QtQuick
import Quickshell.Io
import qs.Commons as Commons
import "lib/Model.js" as Model

// Process-wide Omarchy service for dev.deusvult.vesper.
//
// Owns the persistent event stream (`vesperctl watch`), bounded status refreshes,
// desktop countdown notifications, and overlay summoning. Secrets (Parent PIN)
// cross only via stdin to `vesperctl pin unlock`, never via argv or logs.
Item {
  id: root

  property var shell: null
  property var manifest: null
  property var settings: ({})

  property string configuredCommand: ""
  property string configuredSocketPath: ""
  property bool configuredNotifications: true
  property int configuredRefreshSeconds: 30

  readonly property string pluginId: (manifest && manifest.id) ? String(manifest.id) : "dev.deusvult.vesper"
  readonly property var barEntrySettings: Model.extractBarSettings(shell ? shell.barConfig : null, pluginId)
  readonly property string helperCommand: {
    let configured = configuredCommand !== "" ? configuredCommand
      : (barEntrySettings && barEntrySettings.command ? String(barEntrySettings.command)
        : (settings && settings.command ? String(settings.command) : "vesperctl"))
    return Model.isValidCommand(configured) ? configured.trim() : "vesperctl"
  }
  readonly property string socketPath: {
    let configured = configuredSocketPath !== "" ? configuredSocketPath
      : (barEntrySettings && barEntrySettings.socketPath ? String(barEntrySettings.socketPath)
        : (settings && settings.socketPath ? String(settings.socketPath) : "/run/vesper/ctl.sock"))
    return Model.isValidSocketPath(configured) ? configured.trim() : "/run/vesper/ctl.sock"
  }
  readonly property bool notificationsEnabled: configuredNotifications
    && (!barEntrySettings || barEntrySettings.showNotifications !== false)
    && (!settings || settings.showNotifications !== false)
  readonly property int refreshSeconds: Model.refreshInterval(
    configuredRefreshSeconds > 0 ? configuredRefreshSeconds
      : (barEntrySettings && barEntrySettings.refreshSeconds !== undefined ? barEntrySettings.refreshSeconds
        : (settings ? settings.refreshSeconds : 30))
  )

  onSocketPathChanged: scheduleReconfigure()
  onHelperCommandChanged: scheduleReconfigure()

  function scheduleReconfigure() {
    if (statusProc.running) statusProc.running = false
    if (watchProc.running) watchProc.running = false
    reconnectBackoffMs = 2000
    reconfigureTimer.restart()
  }

  property var familyState: Model.defaultState()
  property var setupState: Model.defaultSetupState()
  property bool busy: false
  property bool actionBusy: false
  property bool setupBusy: false
  property string actionStatus: ""
  property bool actionOk: false
  property int refreshGeneration: 0
  property int reconnectBackoffMs: 2000
  property int activeRefreshGeneration: 0

  signal statusUpdated(var nextState)
  signal requestSent(bool ok, string message)
  signal pinUnlockFinished(bool ok, string message)

  function configure(command, sockPath, notifications, refreshSecs) {
    let nextCmd = Model.isValidCommand(String(command || "")) ? String(command).trim() : ""
    let nextSock = Model.isValidSocketPath(String(sockPath || "")) ? String(sockPath).trim() : ""
    let changed = (nextCmd !== "" && nextCmd !== configuredCommand)
      || (nextSock !== "" && nextSock !== configuredSocketPath)
    if (nextCmd !== "") configuredCommand = nextCmd
    if (nextSock !== "") configuredSocketPath = nextSock
    configuredNotifications = notifications !== false
    configuredRefreshSeconds = Model.refreshInterval(refreshSecs)
    if (changed) {
      scheduleReconfigure()
    }
  }

  function refresh() {
    if (statusProc.running) return
    refreshGeneration += 1
    activeRefreshGeneration = refreshGeneration
    busy = true
    statusProc.command = [root.helperCommand, "--socket", root.socketPath, "--json", "status"]
    statusTimeout.restart()
    statusProc.running = true
  }

  function refreshSetup() {
    if (setupProc.running) return
    setupProc.actionKind = "status"
    setupProc.command = [root.helperCommand, "--socket", root.socketPath, "--json", "setup", "status"]
    setupTimeout.restart()
    setupProc.running = true
  }

  function enableTailscaleServe(httpsPort) {
    if (setupProc.running) return false
    var port = Math.round(Number(httpsPort) || 8443)
    if (port !== 443 && (port < 1024 || port > 65535)) port = 8443
    setupBusy = true
    setupProc.actionKind = "tailscale"
    setupProc.command = [
      root.helperCommand,
      "--socket", root.socketPath,
      "--json",
      "setup", "tailscale",
      "--https-port", String(port)
    ]
    setupTimeout.restart()
    setupProc.running = true
    return true
  }

  function claimOwnerAndSetup(enableTailscale, httpsPort) {
    if (setupProc.running) return false
    var port = Math.round(Number(httpsPort) || 8443)
    if (port !== 443 && (port < 1024 || port > 65535)) port = 8443
    var args = [
      root.helperCommand,
      "--socket", root.socketPath,
      "--json",
      "setup", "claim-owner",
      "--https-port", String(port)
    ]
    if (enableTailscale) {
      args.push("--enable-tailscale")
    }
    setupBusy = true
    setupProc.actionKind = "claim"
    setupProc.command = args
    setupTimeout.restart()
    setupProc.running = true
    return true
  }

  function openDashboard() {
    if (openProc.running) return false
    if (setupState && Model.isSafeHttpsUrl(setupState.serveUrl)) {
      openProc.fallbackUrl = setupState.serveUrl
      openProc.usedFallback = false
      openProc.command = ["omarchy-launch-webapp", setupState.serveUrl]
      openProc.running = true
      return true
    }
    openProc.fallbackUrl = ""
    openProc.usedFallback = true
    openProc.command = ["vesper-console"]
    openProc.running = true
    return true
  }

  function summonOverlay(payloadObj) {
    if (!root.shell || typeof root.shell.summon !== "function") return false
    var payload = JSON.stringify(payloadObj || ({ mode: "status" }))
    root.shell.summon(root.pluginId, payload)
    return true
  }

  function hideOverlay() {
    if (!root.shell || typeof root.shell.hide !== "function") return false
    root.shell.hide(root.pluginId)
    return true
  }

  function sendNotification(summary, body, urgency) {
    if (!root.notificationsEnabled) return
    if (notifyProc.running) return
    var safeSummary = Model.sanitizePlainText(summary, 96)
    var safeBody = Model.sanitizePlainText(body, 200)
    var safeUrgency = (urgency === "critical" || urgency === "low") ? urgency : "normal"
    if (safeSummary === "") return
    notifyProc.command = [
      "notify-send",
      "-a", "Vesper",
      "-u", safeUrgency,
      "--",
      safeSummary,
      safeBody
    ]
    notifyProc.running = true
  }

  function submitTimeRequest(minutes, kind, note, target) {
    if (actionProc.running) return false
    var clampedMins = Model.clampMinutes(minutes)
    var safeKind = (kind === "downtime-bypass" || kind === "unlock-app") ? kind : "more-time"
    var safeNote = Model.sanitizePlainText(note || "", Model.MAX_NOTE_LEN)
    var safeTarget = Model.sanitizePlainText(target || "", 96)

    var args = [
      root.helperCommand,
      "--socket", root.socketPath,
      "--json",
      "requests", "submit",
      String(clampedMins),
      "--kind", safeKind
    ]
    if (safeTarget.length > 0) {
      args.push("--target")
      args.push(safeTarget)
    }
    if (safeNote.length > 0) {
      args.push("--note")
      args.push(safeNote)
    }

    actionBusy = true
    actionStatus = ""
    actionOk = false
    actionProc.actionKind = "request"
    actionProc.command = args
    actionTimeout.restart()
    actionProc.running = true
    return true
  }

  function submitAdminGrant(username, minutes, kind) {
    if (actionProc.running) return false
    let safeUser = Model.sanitizePlainText(username || "", 64)
    if (safeUser.length === 0) return false
    let clampedMins = Model.clampMinutes(minutes)
    let safeKind = (kind === "downtime-bypass" || kind === "app-unlock" || kind === "app-time")
      ? kind : "screen-time"

    actionBusy = true
    actionStatus = ""
    actionOk = false
    actionProc.actionKind = "grant"
    actionProc.command = [
      root.helperCommand,
      "--socket", root.socketPath,
      "--json",
      "grant", safeUser, String(clampedMins),
      "--kind", safeKind,
      "--reason", "Granted from Omarchy bar"
    ]
    actionTimeout.restart()
    actionProc.running = true
    return true
  }

  function pauseFamily(minutes, reason) {
    if (actionProc.running) return false
    var args = [
      root.helperCommand,
      "--socket", root.socketPath,
      "--json",
      "pause"
    ]
    var mins = Math.round(Number(minutes) || 0)
    if (mins > 0) {
      args.push("--minutes")
      args.push(String(Math.min(1440, mins)))
    }
    var safeReason = Model.sanitizePlainText(reason || "", 48)
    if (safeReason.length > 0) {
      args.push("--reason")
      args.push(safeReason)
    }
    actionBusy = true
    actionStatus = ""
    actionOk = false
    actionProc.actionKind = "pause"
    actionProc.command = args
    actionTimeout.restart()
    actionProc.running = true
    return true
  }

  function resumeFamily() {
    if (actionProc.running) return false
    actionBusy = true
    actionStatus = ""
    actionOk = false
    actionProc.actionKind = "resume"
    actionProc.command = [
      root.helperCommand,
      "--socket", root.socketPath,
      "--json",
      "resume"
    ]
    actionTimeout.restart()
    actionProc.running = true
    return true
  }

  function submitPinUnlock(pin, grantMins, targetUser) {
    if (pinProc.running) return false
    if (!Model.validatePinInput(pin)) {
      actionOk = false
      actionStatus = "PIN must be 4-32 characters"
      pinUnlockFinished(false, actionStatus)
      return false
    }

    let clampedMins = Model.clampMinutes(grantMins)
    let safeUser = Model.sanitizePlainText(targetUser || "", 64)
    let args = [
      root.helperCommand,
      "--socket", root.socketPath,
      "--json",
      "pin", "unlock",
      "--minutes", String(clampedMins)
    ]
    if (safeUser.length > 0 && root.familyState && root.familyState.isAdmin && !root.familyState.callerIsChild) {
      args.push("--user")
      args.push(safeUser)
    }

    actionBusy = true
    actionStatus = ""
    actionOk = false
    pinProc.pendingPin = String(pin).trim()
    pinProc.command = args
    pinTimeout.restart()
    pinProc.running = true
    return true
  }

  function handleWatchLine(line) {
    var evt = Model.parseEventLine(line)
    if (!evt) return

    if (evt.event === "warning" || evt.event === "app_warning") {
      sendNotification("Vesper", evt.message, evt.level === "one_min" ? "critical" : "normal")
      refresh()
    } else if (evt.event === "app_blocked") {
      sendNotification("Vesper", evt.message, "critical")
      summonOverlay({
        mode: "app_blocked",
        appKey: evt.appKey,
        appLabel: evt.appLabel,
        reason: evt.reason,
        message: evt.message,
        graceSecs: 0,
        enforced: false
      })
      refresh()
    } else if (evt.event === "lock_overlay") {
      sendNotification("Vesper", evt.message, "critical")
      summonOverlay({
        mode: "lock",
        reason: evt.reason,
        message: evt.message,
        graceSecs: evt.graceSecs,
        enforced: true
      })
      refresh()
    } else if (evt.event === "status_changed" || evt.event === "request_resolved") {
      refresh()
    } else if (evt.event === "request_created") {
      refresh()
    } else if (evt.event === "remote_session_changed") {
      let guardian = evt.guardianName !== "" ? evt.guardianName : "Guardian"
      let note = evt.active
        ? guardian + " is viewing your screen"
        : guardian + " stopped viewing your screen"
      sendNotification("Vesper", note, "normal")
      refresh()
    } else if (evt.event === "pair_code_requested") {
      let hub = evt.hubName !== "" ? evt.hubName : "Vesper Hub"
      let code = evt.pairCode !== "" ? evt.pairCode : ""
      if (code !== "") {
        sendNotification("Vesper Pairing Request", hub + " wants to connect — Pair Code: " + code, "critical")
      }
      refreshSetup()
    }
  }

  function startWatch() {
    if (watchProc.running) return
    watchProc.command = [root.helperCommand, "--socket", root.socketPath, "watch"]
    watchProc.running = true
  }

  Component.onCompleted: {
    refresh()
    startWatch()
  }

  Component.onDestruction: {
    if (watchProc.running) watchProc.running = false
    if (statusProc.running) statusProc.running = false
    if (setupProc.running) setupProc.running = false
    if (actionProc.running) actionProc.running = false
    if (pinProc.running) pinProc.running = false
  }

  Process {
    id: statusProc
    stdout: StdioCollector {
      onStreamFinished: {
        statusTimeout.stop()
        if (root.activeRefreshGeneration !== root.refreshGeneration) return
        root.busy = false
        let next = Model.parseStatusResponse(this.text)
        let wasBlocked = root.familyState && root.familyState.managed && !root.familyState.allowed
        let hadFocus = root.familyState && root.familyState.managed && root.familyState.focusActive === true
        root.familyState = next
        root.statusUpdated(next)
        if (next.daemonReachable && next.isAdmin && !root.setupState.loaded) {
          root.refreshSetup()
        }
        if (next.daemonReachable && next.managed && !hadFocus && next.focusActive) {
          let label = next.focusReason !== "" ? (" (" + next.focusReason + ")") : ""
          let suffix = next.focusPauseBudget ? " — daily play budget paused" : ""
          root.sendNotification("Vesper", "Focus Mode started" + label + suffix, "normal")
        } else if (next.daemonReachable && next.managed && hadFocus && !next.focusActive) {
          root.sendNotification("Vesper", "Focus Mode ended", "normal")
        }
        if (wasBlocked && next.managed && next.allowed) {
          root.hideOverlay()
        }
      }
    }
    onExited: function(exitCode) {
      statusTimeout.stop()
      if (root.activeRefreshGeneration !== root.refreshGeneration) return
      root.busy = false
      if (exitCode !== 0 && !root.familyState.daemonReachable) {
        let offline = Model.defaultState()
        offline.errorMessage = "vesperd unreachable"
        root.familyState = offline
        root.statusUpdated(offline)
      }
    }
  }

  Timer {
    id: statusTimeout
    interval: 2500
    onTriggered: {
      root.busy = false
      if (statusProc.running) statusProc.signal(9)
    }
  }

  Process {
    id: watchProc
    stdout: SplitParser {
      onRead: function(data) {
        root.reconnectBackoffMs = 2000
        root.handleWatchLine(data)
      }
    }
    onExited: {
      reconnectTimer.interval = root.reconnectBackoffMs
      root.reconnectBackoffMs = Math.min(60000, root.reconnectBackoffMs * 2)
      reconnectTimer.restart()
    }
  }

  Timer {
    id: reconfigureTimer
    interval: 120
    onTriggered: {
      root.startWatch()
      root.refresh()
    }
  }

  Timer {
    id: reconnectTimer
    interval: 2000
    onTriggered: root.startWatch()
  }

  Timer {
    id: fallbackPollTimer
    interval: root.refreshSeconds * 1000
    running: true
    repeat: true
    onTriggered: root.refresh()
  }

  Process {
    id: actionProc
    property string actionKind: ""
    stdout: StdioCollector {
      onStreamFinished: {
        actionTimeout.stop()
        root.actionBusy = false
        var ok = false
        var msg = "Request failed"
        try {
          let parsed = JSON.parse(this.text || "{}")
          if (parsed && parsed.type === "ok") {
            ok = true
            if (actionProc.actionKind === "grant") msg = "Time granted"
            else if (actionProc.actionKind === "pause") msg = "All kids paused"
            else if (actionProc.actionKind === "resume") msg = "All kids resumed"
            else msg = "Request sent"
          } else if (parsed && parsed.message) {
            msg = Model.sanitizePlainText(parsed.message, 160)
          }
        } catch (e) {
          msg = "Unexpected daemon response"
        }
        root.actionOk = ok
        root.actionStatus = msg
        root.requestSent(ok, msg)
        root.refresh()
      }
    }
    onExited: function(exitCode) {
      actionTimeout.stop()
      if (root.actionBusy) {
        root.actionBusy = false
        if (exitCode !== 0) {
          root.actionOk = false
          root.actionStatus = "Request failed"
          root.requestSent(false, root.actionStatus)
        }
      }
    }
  }

  Timer {
    id: actionTimeout
    interval: 3000
    onTriggered: {
      root.actionBusy = false
      if (actionProc.running) actionProc.signal(9)
      root.actionOk = false
      root.actionStatus = "Request timed out"
      root.requestSent(false, root.actionStatus)
    }
  }

  Process {
    id: pinProc
    property string pendingPin: ""
    stdinEnabled: true
    onStarted: {
      var secret = pendingPin
      pendingPin = ""
      if (secret.length > 0) {
        pinProc.write(secret + "\n")
      }
      pinProc.stdinEnabled = false
    }
    stdout: StdioCollector {
      onStreamFinished: {
        pinTimeout.stop()
        pinProc.pendingPin = ""
        root.actionBusy = false
        var ok = false
        var msg = "Incorrect parent PIN"
        try {
          let parsed = JSON.parse(this.text || "{}")
          if (parsed && parsed.type === "ok") {
            ok = true
            msg = "Session unlocked"
          } else if (parsed && parsed.message) {
            msg = Model.sanitizePlainText(parsed.message, 160)
          }
        } catch (e) {
          msg = "Unable to verify PIN"
        }
        root.actionOk = ok
        root.actionStatus = msg
        root.pinUnlockFinished(ok, msg)
        if (ok) {
          root.hideOverlay()
          root.refresh()
        }
      }
    }
    onExited: function(exitCode) {
      pinTimeout.stop()
      pinProc.pendingPin = ""
      pinProc.stdinEnabled = true
      if (root.actionBusy) {
        root.actionBusy = false
        if (exitCode !== 0) {
          root.actionOk = false
          root.actionStatus = "Unable to verify PIN"
          root.pinUnlockFinished(false, root.actionStatus)
        }
      }
    }
  }

  Timer {
    id: pinTimeout
    interval: 4000
    onTriggered: {
      pinProc.pendingPin = ""
      root.actionBusy = false
      if (pinProc.running) pinProc.signal(9)
      root.actionOk = false
      root.actionStatus = "PIN verification timed out"
      root.pinUnlockFinished(false, root.actionStatus)
    }
  }

  Process {
    id: setupProc
    property string actionKind: "status"
    stdout: StdioCollector {
      onStreamFinished: {
        setupTimeout.stop()
        root.setupBusy = false
        let next = Model.parseSetupResponse(this.text)
        if (next.loaded) {
          root.setupState = next
          if (setupProc.actionKind === "tailscale" || setupProc.actionKind === "claim") {
            let msg = setupProc.actionKind === "claim"
              ? ("Owner set: " + next.ownerDisplayName)
              : (next.serveUrl !== "" ? ("Tailscale PWA ready: " + next.serveUrl) : "Tailscale Serve configured")
            root.requestSent(true, msg)
            if (next.serveUrl !== "") {
              root.openDashboard()
            }
          }
        } else if (setupProc.actionKind === "tailscale" || setupProc.actionKind === "claim") {
          root.requestSent(false, next.errorMessage !== "" ? next.errorMessage : "Setup failed")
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

  Timer {
    id: setupTimeout
    interval: 8000
    onTriggered: {
      root.setupBusy = false
      if (setupProc.running) setupProc.signal(9)
    }
  }

  Process {
    id: openProc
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
    id: notifyProc
  }

  Commons.ShellIpc {
    enabled: true
    target: root.pluginId

    function refresh(): void { root.refresh() }
    function status(): string { return JSON.stringify(root.familyState) }
    function showOverlay(): void {
      root.summonOverlay({
        mode: "pin",
        targetUser: root.familyState ? root.familyState.username : "",
        enforced: false
      })
    }
    function hideOverlay(): void { root.hideOverlay() }
  }
}
