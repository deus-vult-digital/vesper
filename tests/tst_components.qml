import QtQuick
import QtTest
import Quickshell
import Quickshell.Hyprland
import Quickshell.Wayland
import qs.Commons
import "../lib/Model.js" as Model

Item {
  id: harness
  width: 400
  height: 600

  QtObject {
    id: fakeBar
    property string fontFamily: "monospace"
    property color barForeground: "#ffffff"
    property bool vertical: false
    property int barSize: 26
    property var shell: null
    property var moduleWidgets: function(id) { return [] }
  }

  FocusScope { id: formWindow; anchors.fill: parent }
  FocusScope { id: coverWindow; anchors.fill: parent }

  TestCase {
    name: "VesperQmlComponents"
    when: windowShown

    function create(file, properties) {
      var component = Qt.createComponent("../" + file)
      compare(component.status, Component.Ready, file + " failed to load: " + component.errorString())
      var object = component.createObject(harness, properties || {})
      verify(object !== null, file + " instance should be created")
      return object
    }

    // Every item under one, matching a test.
    function itemsWhere(item, matches) {
      var found = []
      for (var i = 0; i < item.children.length; i++) {
        if (matches(item.children[i])) found.push(item.children[i])
        found = found.concat(itemsWhere(item.children[i], matches))
      }
      return found
    }

    // As in Quickshell, a program that can't start only stops running. env and sh can start, and exit with 127.
    function failToStart(proc) {
      proc.running = false
      if (proc.command[0] === "env" || proc.command[0] === "/bin/sh") proc.exited(127, 0)
    }

    // What the tray asks vesperctl for.
    function asked(proc) {
      compare(proc.command.slice(0, 2), ["/bin/sh", "-c"])
      return proc.command.slice(4)
    }

    // Ends the running status poll. Without a payload it fails.
    function answer(svc, payload) {
      var proc = findChild(svc, "statusProc")
      proc.stdout.text = payload ? JSON.stringify({ type: "ok", data: { kind: "status", payload: payload } }) : ""
      proc.running = false
      proc.stdout.streamFinished()
      proc.exited(payload ? 0 : 9, 0)
    }

    // The same answer from this computer's vesperd and, where the tray asks it too, from the Hub.
    function answerAll(svc, payload) {
      answer(svc, payload)
      if (!svc.childHere) answer(svc, payload)
    }

    function test_service_and_panel_instantiate_with_cursor_surface_rows() {
      var svc = create("Service.qml")

      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })

      var panel = create("Panel.qml", {
        bar: fakeBar
      })
      compare(panel.famService, svc)

      // Populate kid view with active app limits & requestable games so all
      // Ui.CursorSurface delegates (appLimitRow, pickGameToggle, gameRow) instantiate.
      svc.familyState = Object.assign({}, svc.familyState, {
        daemonReachable: true,
        managed: true,
        isAdmin: false,
        callerIsChild: true,
        username: "alex",
        displayName: "Alex",
        allowed: true,
        dailyLimitSecs: 0,
        activeAppLimits: [
          {
            ruleId: "r1",
            label: "All Games",
            matchType: "category",
            matchValue: "games",
            action: "block",
            allowedNow: false,
            remainingSecs: -1,
            usedSecs: 0,
            dailyLimitSecs: 0
          },
          { label: "youtube.com", matchType: "category", matchValue: "youtube.com", action: "limit", allowedNow: false, remainingSecs: 0, usedSecsToday: 1200, dailyLimitSecs: 1200 }
        ],
        requestableGames: [
          {
            appKey: "steam:413150",
            label: "Stardew Valley",
            allowedNow: false,
            remainingSecs: -1
          }
        ]
      })
      panel.showGamePicker = true
      wait(10)

      compare(panel.isKidView, true)
      compare(panel.showGamePicker, true)
      compare(panel.showLocalAiSection, false)
      compare(itemsWhere(panel, item => item.target !== undefined && item.canTap === true).map(item => item.target), ["category:games", "youtube.com"])

      // Exercise kid Local AI launcher section + Pi|OMP switcher when both harnesses exist.
      svc.hasPiHarness = true
      svc.hasOmpHarness = true
      svc.familyState = Object.assign({}, svc.familyState, {
        localAi: {
          enabled: true,
          host: "dad-spark",
          dns: "dad-spark.tail1234.ts.net",
          revision: 2,
          preferredHarness: "auto",
          ompAutoApprove: false,
          models: [
            { recipe: "qwen3.8-27b-gufo", name: "Qwen3.8 27B", vendor: "qwen", unit: "active", active: true, ctx: 131072 },
            { recipe: "inkling-2-mini", name: "Inkling 2 Mini", vendor: "thinking-machines", unit: "inactive", active: false, ctx: 262144 }
          ]
        }
      })
      wait(10)
      compare(panel.showLocalAiSection, true)
      compare(panel.canSwitchAiHarness, true)
      compare(panel.effectiveAiHarness, "pi")
      panel.selectedAiHarness = "omp"
      compare(panel.effectiveAiHarness, "omp")

      // Locked child must hide Local AI section.
      svc.familyState = Object.assign({}, svc.familyState, { allowed: false })
      wait(10)
      compare(panel.showLocalAiSection, false)
      svc.familyState = Object.assign({}, svc.familyState, { allowed: true })

      // Also exercise parent household view (kidRowItem Ui.CursorSurface delegate).
      svc.familyState = Object.assign({}, svc.familyState, {
        isAdmin: true,
        callerIsChild: false,
        managed: false,
        childCount: 1,
        children: [
          {
            username: "alex",
            displayName: "Alex",
            allowed: true,
            focusActive: false,
            remainingSecs: -1,
            dailyLimitSecs: 0
          }
        ]
      })
      wait(10)
      compare(panel.isParentView, true)

      panel.destroy()
      svc.destroy()
      fakeBar.shell = null
    }

    function test_panel_reflects_request_rate_limit_states() {
      var svc = create("Service.qml")

      var fakeShell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      fakeBar.shell = fakeShell

      var panel = create("Panel.qml", { bar: fakeBar })

      // 1. Eligible kid state
      svc.familyState = Object.assign({}, svc.familyState, {
        daemonReachable: true,
        managed: true,
        isAdmin: false,
        callerIsChild: true,
        username: "alex",
        displayName: "Alex",
        allowed: false,
        dailyLimitSecs: 3600,
        remainingSecs: 0,
        lockReason: "daily_limit_reached",
        pendingRequests: 0,
        requestAllowed: true,
        requestBlockReason: "",
        requestWaitSecs: 0,
        requestRetryAt: ""
      })
      wait(10)
      compare(panel.requestBlocked, false)
      compare(panel.requestBlockedHint, "")

      // 2. Pending request blocks Panel and prevents triggerRequest from calling daemon
      svc.familyState = Object.assign({}, svc.familyState, {
        pendingRequests: 1,
        requestAllowed: false,
        requestBlockReason: "pending_request",
        requestWaitSecs: 0,
        requestRetryAt: ""
      })
      wait(10)
      compare(panel.requestBlocked, true)
      compare(panel.requestBlockedHint, "request.pendingNotice")
      panel.triggerRequest(30)
      compare(panel.localFeedback, "request.pendingNotice")

      // 3. Wall-clock approved cooldown resolves cooldownWait i18n key
      svc.familyState = Object.assign({}, svc.familyState, {
        allowed: true,
        remainingSecs: 1800,
        pendingRequests: 0,
        requestAllowed: false,
        requestBlockReason: "approved_cooldown",
        requestWaitSecs: 1200,
        requestRetryAt: "2026-12-19T20:20:00Z"
      })
      wait(10)
      compare(panel.requestBlocked, true)
      compare(panel.requestBlockedHint, "request.cooldownWait")

      // 4. Active-usage screen-time cooldown resolves cooldownScreenTime i18n key
      svc.familyState = Object.assign({}, svc.familyState, {
        requestWaitSecs: 900,
        requestRetryAt: ""
      })
      wait(10)
      compare(panel.requestBlocked, true)
      compare(panel.requestBlockedHint, "request.cooldownScreenTime")

      // 5. Parent view is never request-blocked even when child is in cooldown
      svc.familyState = Object.assign({}, svc.familyState, {
        isAdmin: true,
        callerIsChild: false
      })
      wait(10)
      compare(panel.isParentView, true)
      compare(panel.requestBlocked, false)

      panel.destroy()
      svc.destroy()
      fakeBar.shell = null
    }

    function test_panel_surfaces_upstream_release_updates_for_parents_only() {
      var svc = create("Service.qml", {
        manifest: { id: "dev.deusvult.vesper", version: "0.14.0" }
      })
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })

      var panel = create("Panel.qml", { bar: fakeBar })

      // 1. Parent with upstream update -> shows arrow badge & upstream banner
      svc.familyState = Object.assign({}, svc.familyState, {
        daemonReachable: true,
        daemonVersion: "0.14.0",
        isAdmin: true,
        callerIsChild: false,
        managed: false,
        pendingRequests: 0,
        releaseLatestVersion: "0.15.0",
        releaseUpdateAvailable: true,
        releaseSource: "pkg.deusvult.dev"
      })
      wait(10)
      compare(svc.upstreamUpdateAvailable, true)
      compare(panel.hasUpstreamUpdate, true)
      compare(panel.barLabel, "\u2191")

      // 2. Pending kid request count takes precedence in barLabel over update arrow
      svc.familyState = Object.assign({}, svc.familyState, {
        pendingRequests: 2
      })
      wait(10)
      compare(panel.hasUpstreamUpdate, true)
      compare(panel.barLabel, "2")

      // 3. Once daemon is ahead of loaded plugin (reload needed), reload prompt supersedes upstream banner
      svc.familyState = Object.assign({}, svc.familyState, {
        pendingRequests: 0,
        daemonVersion: "0.15.0",
        releaseLatestVersion: "0.16.0",
        releaseUpdateAvailable: true
      })
      wait(10)
      compare(svc.shellReloadRecommended, true)
      compare(svc.upstreamUpdateAvailable, false)
      compare(panel.hasUpstreamUpdate, false)
      compare(panel.barLabel, "\u2191")

      // 4. Child view never surfaces upstream updates or shell reload prompts
      svc.familyState = Object.assign({}, svc.familyState, {
        daemonVersion: "0.15.0",
        isAdmin: false,
        callerIsChild: true,
        managed: true,
        allowed: true,
        dailyLimitSecs: 3600,
        remainingSecs: 1800,
        releaseLatestVersion: "0.16.0",
        releaseUpdateAvailable: true
      })
      wait(10)
      compare(svc.upstreamUpdateAvailable, false)
      compare(panel.hasUpstreamUpdate, false)
      compare(panel.needsShellReload, false)

      panel.destroy()
      svc.destroy()
      fakeBar.shell = null
    }

    function test_kid_toasts_are_quiet_and_deduplicated() {
      var summoned = []
      var hiddenCount = 0
      var fakeShell = ({
        summon: function(pluginId, payloadJson) {
          summoned.push({ pluginId: pluginId, payload: JSON.parse(payloadJson) })
        },
        hide: function(pluginId) {
          hiddenCount += 1
        }
      })

      var svc = create("Service.qml", {
        shell: fakeShell,
        manifest: ({ id: "dev.deusvult.vesper", version: "0.14.0" })
      })

      var notifyProc = findChild(svc, "notifyProc")
      verify(notifyProc !== null, "notifyProc should be discoverable")

      // Kid session state
      svc.familyState = Object.assign({}, svc.familyState, {
        daemonReachable: true,
        daemonVersion: "0.15.0",
        managed: true,
        isAdmin: false,
        callerIsChild: true,
        username: "alex",
        displayName: "Alex",
        allowed: true
      })
      notifyProc.running = false
      notifyProc.command = []

      // Silent kid events: 15m/1m warnings, app warnings, app blocks, lock overlays,
      // Gliff viewing start/stop, pairing events, and another child's 5m warning.
      var silentEvents = [
        JSON.stringify({ event: "warning", child_uid: 1001, username: "alex", level: "fifteen_min", remaining_secs: 900, message: "15 minute(s) of screen time remaining." }),
        JSON.stringify({ event: "warning", child_uid: 1001, username: "alex", level: "one_min", remaining_secs: 60, message: "1 minute(s) of screen time remaining." }),
        JSON.stringify({ event: "app_warning", child_uid: 1001, username: "alex", app_key: "steam:413150", app_label: "Stardew Valley", level: "one_min", remaining_secs: 60, message: "1 minute(s) left for Stardew Valley." }),
        JSON.stringify({ event: "app_warning", child_uid: 1002, username: "maya", app_key: "steam:413150", app_label: "Stardew Valley", level: "five_min", remaining_secs: 300, message: "5 minute(s) left for Stardew Valley." }),
        JSON.stringify({ event: "app_blocked", child_uid: 1001, username: "alex", app_key: "steam:413150", app_label: "Stardew Valley", reason: "All Games is blocked.", message: "All Games is blocked." }),
        JSON.stringify({ event: "lock_overlay", child_uid: 1001, username: "alex", reason: "daily_limit_reached", grace_secs: 15, message: "Daily screen time limit reached." }),
        JSON.stringify({ event: "remote_session_changed", child_uid: 1001, username: "alex", active: true, guardian_name: "Dad" }),
        JSON.stringify({ event: "remote_session_changed", child_uid: 1001, username: "alex", active: false, guardian_name: "Dad" }),
        JSON.stringify({ event: "pair_code_requested", code: "123 456", hub_name: "Parent Hub", expires_in_secs: 300 }),
        JSON.stringify({ event: "warning", child_uid: 1002, username: "maya", level: "five_min", remaining_secs: 300, message: "5 minute(s) of screen time remaining." })
      ]
      for (var i = 0; i < silentEvents.length; i++) {
        svc.handleWatchLine(silentEvents[i])
        compare(notifyProc.running, false, "event should not trigger a desktop toast on kid session: " + silentEvents[i])
      }

      // Overlays still fire for blocking events without redundant toasts
      compare(summoned.length, 3)
      compare(summoned[0].payload.mode, "app_blocked")
      compare(summoned[1].payload.mode, "lock")
      compare(summoned[2].payload.mode, "pair_request")

      // Single 5-minute pre-lock warning fires a normal, auto-expiring, replaceable toast
      var fiveMinEvt = JSON.stringify({ event: "warning", child_uid: 1001, username: "alex", level: "five_min", remaining_secs: 300, message: "5 minute(s) of screen time remaining." })
      svc.handleWatchLine(fiveMinEvt)
      compare(notifyProc.running, true)
      verify(notifyProc.command.indexOf("normal") !== -1)
      verify(notifyProc.command.indexOf("-t") !== -1)
      verify(notifyProc.command.indexOf("6000") !== -1)
      verify(notifyProc.command.indexOf("string:x-canonical-private-synchronous:vesper-countdown") !== -1)
      // Under a fullscreen game Omarchy shows only what has its own name.
      compare(notifyProc.command[notifyProc.command.indexOf("-a") + 1], "omarchy-action")

      // Immediate duplicate within 30s is deduplicated
      notifyProc.running = false
      notifyProc.command = []
      svc.handleWatchLine(fiveMinEvt)
      compare(notifyProc.running, false)

      // Parent session still gets request_created and security_alert toasts with replace hints
      svc.familyState = Object.assign({}, svc.familyState, {
        isAdmin: true,
        callerIsChild: false,
        managed: false,
        children: [{ username: "alex", displayName: "Alex" }]
      })
      svc.handleWatchLine(JSON.stringify({
        event: "request_created",
        request: { id: "r1", child_uid: 1001, username: "alex", kind: "more_time", requested_mins: 30, note: "Homework" }
      }))
      compare(notifyProc.running, true)
      verify(notifyProc.command.indexOf("normal") !== -1)
      verify(notifyProc.command.indexOf("string:x-canonical-private-synchronous:vesper-request") !== -1)
      compare(notifyProc.command[notifyProc.command.indexOf("-a") + 1], "Vesper")

      notifyProc.running = false
      notifyProc.command = []
      svc.handleWatchLine(JSON.stringify({
        event: "security_alert",
        child_uid: 1001,
        severity: "severe",
        action: "pin_unlock_failed",
        message: "3 failed PIN attempts"
      }))
      compare(notifyProc.running, true)
      verify(notifyProc.command.indexOf("critical") !== -1)
      verify(notifyProc.command.indexOf("string:x-canonical-private-synchronous:vesper-security") !== -1)

      // A toast that arrives while another is being sent waits for its turn.
      svc.sendNotification("Second", "", "normal", "a")
      svc.sendNotification("Third", "", "normal", "b")
      verify(notifyProc.command.indexOf("critical") !== -1)
      notifyProc.running = false
      compare(notifyProc.command.slice(-2), ["Second", ""])
      notifyProc.running = false
      compare(notifyProc.command.slice(-2), ["Third", ""])
      notifyProc.running = false
      compare(notifyProc.running, false)

      svc.destroy()
    }

    function test_a_slow_hub_does_not_invite_granting_time_twice() {
      var svc = Qt.createComponent("../Service.qml").createObject(harness)
      verify(svc.submitAdminGrant("alex", 30, "screen-time"))
      wait(3300) // A remote Hub may take up to 15s to answer.
      compare(svc.actionBusy, true, "the grant must stay pending, or the parent grants it again")
      compare(svc.actionStatus, "")

      // Past that, the parent hears about it once.
      var messages = []
      svc.requestSent.connect(function(ok, message) { messages.push(message) })
      var actionProc = findChild(svc, "actionProc")
      findChild(svc, "actionTimeout").triggered()
      actionProc.stdout.text = ""
      actionProc.stdout.streamFinished()
      actionProc.running = false
      actionProc.exited(9, 0)
      compare(messages, ["Request timed out"])
      svc.destroy()
    }

    function test_failed_status_polls_do_not_change_whose_computer_this_is() {
      var shown = []
      var hidden = 0
      var svc = Qt.createComponent("../Service.qml").createObject(harness, {
        shell: ({ summon: function(id, json) { shown.push(JSON.parse(json).mode) }, hide: function(id) { hidden += 1 } })
      })
      var poll = function(payload) { svc.refresh(); answerAll(svc, payload) }
      var lockAlex = JSON.stringify({ event: "lock_overlay", child_uid: 1001, username: "alex", reason: "daily_limit_reached", grace_secs: 60, message: "Time is up" })
      var parent = { managed: false, is_admin: true, caller_is_child: false, children: [] }
      var alex = function(allowed) {
        return { managed: true, is_admin: false, caller_is_child: true, children: [{ child: { username: "alex", display_name: "Alex" }, access: { allowed: allowed } }] }
      }

      // A parent's PC, before the first status and after a failed one.
      svc.handleWatchLine(lockAlex)
      poll(null)
      poll(parent)
      compare(svc.familyState.isAdmin, true)
      poll(null)
      compare(svc.familyState.isAdmin, true)
      compare(svc.familyState.daemonReachable, false)
      svc.handleWatchLine(lockAlex)
      compare(shown, [], "a child's lock screen must never cover a parent's PC")
      svc.destroy()

      // The child's own PC: a lock before the first status shows once it is known, and unlocking always clears it.
      svc = Qt.createComponent("../Service.qml").createObject(harness, {
        shell: ({ summon: function(id, json) { shown.push(JSON.parse(json).mode) }, hide: function(id) { hidden += 1 } })
      })
      svc.handleWatchLine(lockAlex)
      svc.handleWatchLine(JSON.stringify({ event: "status_changed", child_uid: 1001, username: "alex" }))
      poll(alex(false))
      compare(shown, ["lock"])
      poll(null)
      poll(alex(true))
      compare(hidden, 1, "the lock screen must clear after a failed poll")
      svc.destroy()
    }

    function test_the_popouts_text_is_readable_in_every_theme() {
      var svc = create("Service.qml", { manifest: { version: "1.2.3" } })
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      var panel = create("Panel.qml", { bar: fakeBar })
      answerAll(svc, { managed: true, is_admin: false, caller_is_child: true, daemon_version: "1.2.3", children: [{ child: { username: "alex", display_name: "Alex" },
        access: { allowed: true, remaining_secs: 240, daily_limit_secs: 7200, active_secs_today: 6960 },
        active_app_limits: [{ label: "Games", action: "limit", allowed_now: true, remaining_secs: 240 }, { label: "Videos", action: "limit", allowed_now: false, remaining_secs: 0 }],
        local_ai: { enabled: true, host: "dad-spark", models: [{ recipe: "qwen", unit: "inactive" }] } }] })
      panel.open()
      var light = function(c) { return [c.r, c.g, c.b].map(v => v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4)).reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i], 0) }
      var names = ["foreground", "accent", "urgent", "warning", "muted"]
      var before = names.map(name => Color[name]), paper = Color.popups.background, ink = Color.popups.text
      for (var theme of [["#faf4ed", "#575279", "#56949f", "#b4637a", "#ea9d34", "#dfdad9"], ["#222222", "#c2c2b0", "#78824b", "#685742", "#b36d43", "#333333"]]) {
        Color.popups.background = theme[0]
        Color.popups.text = theme[1]
        names.forEach((name, i) => Color[name] = theme[i + 1])
        var texts = itemsWhere(panel, item => item.tint !== undefined && typeof item.text === "string" && item.visible && item.text !== "")
        for (var tint of theme.slice(1)) {
          if (tint !== theme[2]) verify(texts.some(t => String(t.tint) === tint), tint + " in " + texts.map(t => t.text + " " + t.tint).join(", "))
        }
        for (var t of texts) {
          var a = light(t.color), b = light(Color.popups.background)
          verify(t.opacity === 1 && (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05) >= 3, t.text + " in " + t.color + " on " + theme[0])
        }
      }
      names.forEach((name, i) => Color[name] = before[i])
      Color.popups.background = paper
      Color.popups.text = ink
      panel.destroy(); svc.destroy()
      fakeBar.shell = null
    }

    function test_the_lock_screen_hides_what_is_behind_it() {
      var overlay = create("Overlay.qml")
      var backdrop = findChild(overlay, "backdrop")
      var solid = Color.menu.background
      Color.menu.background = "#80101315" // Some themes have see-through menus.
      overlay.open(JSON.stringify({ mode: "app_blocked", app_key: "game" }))
      verify(backdrop.color.a < 1, "a notice about one app only dims the desktop")
      overlay.open(JSON.stringify({ mode: "lock", enforced: true }))
      compare(backdrop.color.a, 1)
      tryCompare(backdrop, "opacity", 1)
      verify(backdrop.width === overlay.width && backdrop.height === overlay.height)
      Color.menu.background = "transparent"
      var themeBackground = Color.background
      Color.background = "#eff1f5"
      compare(backdrop.color, "#eff1f5", "without a menu background, the lock screen uses the theme's own")
      compare(findChild(overlay, "card").color, "#eff1f5")
      Color.background = themeBackground
      Color.menu.background = solid
      overlay.destroy()
    }

    function test_the_lock_screen_comes_back_after_the_desktop_restarts() {
      var ready = true
      var overlay = null
      var start = function() {
        if (overlay) overlay.destroy()
        overlay = create("Overlay.qml")
        var svc = create("Service.qml", { shell: ({
          summon: function(id, json) { if (ready) overlay.open(json); return ready },
          hide: function(id) { overlay.close() }
        }) })
        overlay.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
        return svc
      }
      var poll = answerAll
      var alex = function(reason, next) {
        return { managed: true, is_admin: false, caller_is_child: true, children: [{ child: { username: "alex", display_name: "Alex" },
          access: { allowed: !reason, lock_reason: reason || null, next_allowed: next || null } }] }
      }
      var lock = JSON.stringify({ event: "lock_overlay", username: "alex", reason: "daily_limit_reached", grace_secs: 60, message: "Announced" })

      // A failed first poll and a shell that isn't ready only delay it.
      var svc = start()
      poll(svc, null)
      compare(overlay.opened, false)
      ready = false
      poll(svc, alex("daily_limit_reached", "tomorrow 07:00"))
      compare(overlay.opened, false)
      ready = true
      poll(svc, alex("daily_limit_reached", "tomorrow 07:00"))
      verify(overlay.opened)
      compare(overlay.mode, "lock")
      compare(overlay.reason, "daily_limit_reached")
      compare(overlay.message, "Daily screen time limit reached. Next allowed at tomorrow 07:00.")
      compare(overlay.graceRemaining, 0)
      overlay.dismiss()
      verify(overlay.opened, "the child must not be able to close it")
      // Later statuses leave the PIN form a parent has opened alone, and a grant closes it.
      overlay.showPinForm = true
      poll(svc, alex("daily_limit_reached", "tomorrow 07:00"))
      compare(overlay.showPinForm, true)
      poll(svc, alex())
      compare(overlay.opened, false)
      // A correct PIN closes it at once, and a poll from before the PIN does not bring it back.
      poll(svc, alex("daily_limit_reached"))
      svc.refresh()
      svc.actionBusy = true
      var pin = findChild(svc, "pinProc")
      pin.stdout.text = JSON.stringify({ type: "ok" })
      pin.stdout.streamFinished()
      compare(overlay.opened, false)
      poll(svc, alex("daily_limit_reached"))
      compare(overlay.opened, false)
      poll(svc, alex())
      // A later lockout whose announcement was missed shows too.
      poll(svc, alex("outside_allowed_hours", "tomorrow 07:00"))
      verify(overlay.opened)
      compare(overlay.message, "Screen time is paused for downtime until tomorrow 07:00.")
      svc.destroy()

      // An announced lockout keeps its countdown, whether it comes before the first status or after it.
      for (const first of [null, alex(), alex("daily_limit_reached")]) {
        svc = start()
        if (first) poll(svc, first)
        svc.handleWatchLine(lock)
        if (first) poll(svc, first) // One that was already running.
        poll(svc, alex("daily_limit_reached"))
        poll(svc, alex("daily_limit_reached"))
        compare(overlay.message, "Announced")
        verify(overlay.graceRemaining > 50)
        svc.destroy()
      }

      // Also when the shell was not ready for the first status.
      svc = start()
      ready = false
      poll(svc, alex("daily_limit_reached"))
      ready = true
      svc.handleWatchLine(lock)
      poll(svc, alex("daily_limit_reached"))
      compare(overlay.message, "Announced")
      svc.destroy()

      // Nothing opens for a child with time left, an account without limits or a parent.
      var parent = Object.assign(alex("daily_limit_reached"), { is_admin: true, caller_is_child: false })
      for (const payload of [alex(), { managed: false, is_admin: false, caller_is_child: true, children: [] }, parent]) {
        svc = start()
        poll(svc, payload)
        compare(overlay.opened, false)
        svc.destroy()
      }
      overlay.destroy()
    }

    function test_a_childs_tray_uses_only_this_computers_vesperd() {
      var hidden = 0, shown = []
      var svc = create("Service.qml", { shell: ({ summon: function(id, json) { shown.push(JSON.parse(json).mode) }, hide: function(id) { hidden += 1 } }),
        settings: ({ command: "/home/alex/vesperctl", socketPath: "/home/alex/ctl.sock" }) })
      var statusProc = findChild(svc, "statusProc"), watchProc = findChild(svc, "watchProc")
      var blocked = { managed: true, is_admin: false, caller_is_child: true, children: [{ child: { username: "alex" }, access: { allowed: false, lock_reason: "manual_lock" } }] }
      compare(asked(statusProc), ["--local", "--json", "status"])
      compare(asked(watchProc), ["--local", "watch"])
      answer(svc, blocked)
      compare(shown, ["lock"])
      compare(statusProc.running, false, "the Hub is not asked")
      compare(watchProc.running, true, "the watch goes on")

      // A vesperd that does not answer changes nothing.
      svc.refresh()
      answer(svc, null)
      compare(statusProc.running, false, "nor is it asked now")
      compare(svc.familyState.daemonReachable, false)
      compare(hidden, 0)
      svc.refresh()
      compare(asked(statusProc), ["--local", "--json", "status"])
      verify(svc.submitTimeRequest(15, "more-time", "", ""))
      compare(asked(findChild(svc, "actionProc")).slice(0, 4), ["--local", "--json", "requests", "submit"])
      svc.actionBusy = false
      verify(svc.submitPinUnlock("1234", 15, "", ""))
      compare(asked(findChild(svc, "pinProc")).slice(0, 4), ["--local", "--json", "pin", "unlock"])

      // vesperd may also start after the tray.
      svc.destroy()
      svc = create("Service.qml")
      answer(svc, null)
      answer(svc, { managed: true, is_admin: false, caller_is_child: true, remote_hub: true, children: [{ child: { username: "alex" }, access: { allowed: true } }] })
      compare(svc.familyState.allowed, true)
      svc.refresh()
      answer(svc, blocked)
      compare(svc.familyState.allowed, false)
      svc.destroy()
    }

    function test_a_parents_tray_follows_the_hub_sign_in() {
      var hub = { managed: true, is_admin: true, caller_is_child: false, remote_hub: true, children: [{ child: { username: "alex" }, access: { allowed: true } }] }
      // With no vesperd on this computer, and with one that has no children.
      for (const here of [null, { managed: false, is_admin: true, caller_is_child: false, children: [] }]) {
        var svc = create("Service.qml")
        var statusProc = findChild(svc, "statusProc"), watchProc = findChild(svc, "watchProc")
        answer(svc, here)
        compare(svc.familyState.daemonReachable, false, "the first answer is not shown")
        compare(asked(statusProc), ["--json", "status"])
        compare(statusProc.running, true)
        answer(svc, hub)
        compare(statusProc.running, false)
        compare(svc.familyState.remoteHub, true)
        compare(svc.familyState.children.length, 1)
        // The watch started before that was known, so it starts again.
        compare(watchProc.running, false)
        watchProc.exited(0, 0)
        tryCompare(watchProc, "running", true, 1000)
        compare(asked(watchProc), ["watch"])
        verify(svc.approveRequest("8a2f74fa-8679-4dff-8579-34b18201be6e"))
        compare(asked(findChild(svc, "actionProc")).slice(0, 3), ["--json", "requests", "approve"])
        // A Hub that is away for a moment leaves the household shown.
        svc.refresh()
        answer(svc, here)
        answer(svc, null)
        compare(svc.familyState.children.length, 1)
        compare(svc.familyState.daemonReachable, false)
        svc.destroy()
      }
    }

    function test_a_parent_hears_of_each_request_once() {
      var svc = create("Service.qml"), notifyProc = findChild(svc, "notifyProc")
      var request = function(id, mins) { return { id: id, child_uid: 1001, username: "alex", kind: "more_time", requested_mins: mins, note: "", status: "pending" } }
      var poll = function(requests, parent) {
        answerAll(svc, { managed: true, is_admin: parent !== false, caller_is_child: parent === false, pending_requests: requests,
          children: [{ child: { username: "alex", display_name: "Alex" }, access: { allowed: true } }] })
      }
      var event = function(req) { svc.handleWatchLine(JSON.stringify({ event: "request_created", request: req })) }
      var told = function() {
        var bodies = []
        while (notifyProc.running) {
          bodies.push(notifyProc.command[notifyProc.command.length - 1])
          notifyProc.running = false
        }
        return bodies
      }
      // Sent while the tray was starting, so no event reached it.
      poll([request("r1", 10)])
      compare(told(), ["Alex asked for +10m"])
      svc.refresh()
      poll([request("r1", 10)])
      event(request("r1", 10))
      compare(told(), [], "a parent already knows")

      event(request("r2", 20))
      compare(told(), ["Alex asked for +20m"])
      poll([request("r1", 10)])  // Read before the request.
      poll([request("r1", 10), request("r2", 20)])
      compare(told(), [], "the event came first")

      // Two sent while the watch was reconnecting.
      svc.refresh()
      poll([request("r2", 20), request("r3", 30), request("r4", 40)])
      compare(told(), ["Alex asked for +30m", "Alex asked for +40m"])
      svc.destroy()

      svc = create("Service.qml")
      notifyProc = findChild(svc, "notifyProc")
      poll([request("r5", 50)], false)
      event(request("r5", 50))
      compare(told(), [], "a child is not told")
      svc.destroy()
    }

    function test_the_old_hubs_own_tray_after_a_move() {
      var kids = [{ child: { username: "alex", display_name: "Alex" }, access: { allowed: true, daily_limit_secs: 3600, remaining_secs: 600 }, online: true }]
      var charge = { managed: true, is_admin: true, caller_is_child: false, children: kids }
      var moved = Object.assign({ moved_to: "study-pc", local_ai_wanted: true, pending_requests: [{ id: "8a2f74fa-8679-4dff-8579-34b18201be6e", username: "alex", status: "pending", requested_mins: 15 }] }, charge)
      var there = Object.assign({}, charge, { remote_hub: true })
      var svc = create("Service.qml")
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      var panel = create("Panel.qml", { bar: fakeBar })
      var access = findChild(svc, "signInProc"), logout = findChild(svc, "logoutProc"), watch = findChild(svc, "watchProc")
      var section = findChild(panel, "movedSection"), signIn = findChild(panel, "signInToHubBtn"), openOld = findChild(panel, "openOldHubBtn")
      var shows = (text) => itemsWhere(panel, item => item.visible && item.text === text).length > 0
      var poll = (local, hub) => { svc.refresh(); answer(svc, local); answer(svc, hub) }

      answerAll(svc, charge)
      svc.setupState = Object.assign({}, svc.setupState, { loaded: true, ownerClaimed: true, pinConfigured: true, childCount: 1 })
      verify(!section.visible && shows("Alex") && shows("admin.openDashboard"))

      // Moved, and this parent is not signed in to the new Hub: nothing old, and nothing that would be refused.
      poll(moved, moved)
      verify(section.visible && signIn.visible && openOld.visible && shows("moved.subtitle"))
      for (const old of ["Alex", "+15m", "parent.approve", "admin.openDashboard", "admin.pauseDinner"]) verify(!shows(old), old)
      compare(itemsWhere(panel, item => item.slotSize !== undefined)[0].tooltipText, "tooltip.moved")
      verify(!findChild(svc, "aiHostProc").running, "a model isn't shared with the old Hub")
      signIn.clicked()
      compare(access.command, ["omarchy-launch-floating-terminal-with-presentation", "vesperctl login"])

      // Signed in, with the terminal still open: the new Hub's household, its events, and still a way to the old Hub.
      watch.running = true
      poll(moved, there)
      verify(!watch.running, "it listens to the new Hub from now on")
      verify(shows("Alex") && shows("admin.openDashboard") && !signIn.visible && openOld.visible && !shows("moved.section"))
      poll(moved, null)
      verify(openOld.visible, "the new Hub is off, which is when it is needed")
      openOld.clicked()
      compare(findChild(svc, "openProc").command, ["env", "vesper-console", "--local", "overview"])

      // Erased: the sign-in stays. Taken charge of again: it goes.
      svc.refresh(); answer(svc, { managed: false, is_admin: true, children: [] })
      verify(!logout.running && !section.visible)
      answer(svc, there)
      poll(moved, there)
      svc.refresh(); answer(svc, charge)
      verify(logout.running && !section.visible)
      compare(asked(logout), ["--json", "logout"])
      logout.running = false; logout.exited(0, 0)
      access.running = false; access.exited(0, 0)
      verify(logout.running, "the parent may have finished signing in since")
      logout.running = false; logout.exited(0, 0)
      signIn.clicked(); access.running = false; access.exited(0, 0)
      verify(!logout.running, "a later sign-in stays")

      // The shell starts while the new Hub is off, so nothing is known about the household.
      var fresh = create("Service.qml")
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": fresh }) })
      var late = create("Panel.qml", { bar: fakeBar })
      answer(fresh, moved)
      answer(fresh, null)
      verify(findChild(late, "openOldHubBtn").visible && !findChild(late, "signInToHubBtn").visible)
      late.destroy()
      fresh.destroy()
      panel.destroy()
      svc.destroy()
      fakeBar.shell = null
    }

    function test_an_event_during_a_poll_polls_again() {
      var svc = create("Service.qml")
      var statusProc = findChild(svc, "statusProc")
      var finish = function() {
        statusProc.running = false
        statusProc.stdout.text = JSON.stringify({ type: "ok", data: { kind: "status", payload: { managed: true, children: [] } } })
        statusProc.stdout.streamFinished()
        statusProc.exited(0, 0)
      }
      compare(statusProc.running, true)
      svc.handleWatchLine(JSON.stringify({ event: "status_changed" }))
      svc.handleWatchLine(JSON.stringify({ event: "status_changed" }))
      finish()
      compare(statusProc.running, true, "the first poll may have read the status before the change")
      finish()
      compare(statusProc.running, false, "one more poll is enough")
      svc.destroy()
    }

    function test_an_open_panel_notices_that_the_computer_got_an_owner() {
      var svc = create("Service.qml")
      const setupProc = findChild(svc, "setupProc"), statusProc = findChild(svc, "statusProc")
      const answer = (proc, kind, payload) => { proc.running = false; proc.stdout.text = JSON.stringify({ type: "ok", data: { kind, payload } }); proc.stdout.streamFinished(); proc.exited(0, 0) }
      const poll = () => {
        for (let i = 0; i < 2; i++) { // This computer says it is no child's, then the Hub answers.
          if (!statusProc.running) svc.refresh()
          answer(statusProc, "status", { managed: false, is_admin: true, children: [] })
        }
      }
      poll()
      answer(setupProc, "setup_status", { owner: null })
      compare(svc.setupState.loaded, true)
      poll()
      compare(setupProc.running, true, "somebody may have signed in or moved the Hub here")
      answer(setupProc, "setup_status", { owner: { username: "pat" } })
      compare(svc.setupState.ownerClaimed, true)
      poll()
      compare(setupProc.running, false, "with an owner there is nothing to wait for")
      svc.destroy()
    }

    function test_a_new_computer_asks_what_it_is_when_the_home_has_a_hub() {
      var svc = create("Service.qml")
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: false, isAdmin: true })
      var panel = create("Panel.qml", { bar: fakeBar })
      function setup(more) { svc.setupState = Object.assign({}, svc.setupState, { loaded: true, pairEligible: true, ownerClaimed: false, pairSearching: false, pairHub: "" }, more) }
      function button(text) { return itemsWhere(panel, i => i.text === text && typeof i.clicked === "function" && i.visible)[0] || null }
      const claim = "admin.claimOwner", parent = "admin.isParent", child = "admin.isChild", other = "admin.isOther", second = "admin.secondHub", back = "admin.back"
      function shown() { return [claim, parent, child, other, second, back].filter(t => button(t) !== null) }

      setup({ pairSearching: true })
      compare(shown(), [])
      setup({})
      compare(shown(), [claim])
      setup({ pairHub: "study-pc" })
      compare(shown(), [parent, child, other])
      button(child).clicked()
      compare(shown(), [back])
      button(back).clicked()
      button(other).clicked()
      compare(shown(), [second, back])
      button(back).clicked()
      button(parent).clicked()
      compare(findChild(svc, "parentSignInProc").command.slice(-1), ["vesperctl setup parent"])
      compare(findChild(svc, "parentSignInProc").running, true)
      setup({ ownerClaimed: true })
      compare(shown(), [])
      panel.destroy()
      svc.destroy()
      fakeBar.shell = null
    }

    function test_programs_that_cannot_start_are_noticed() {
      var svc = create("Service.qml")
      var watchProc = findChild(svc, "watchProc")
      wait(200) // Reading the settings at startup restarts it once.
      compare(watchProc.running, true)
      failToStart(watchProc)
      compare(watchProc.running, false)
      tryCompare(watchProc, "running", true, 3000, "the event watcher must try again")

      var openProc = findChild(svc, "openProc")
      svc.setupState = ({ serveUrl: "https://hub.example.ts.net:8443" })
      verify(svc.openDashboard("requests"))
      failToStart(openProc)
      compare(openProc.command, ["xdg-open", "https://hub.example.ts.net:8443#requests"])
      compare(openProc.running, true)

      verify(svc.launchLocalAi("dad-spark", "qwen3.8-27b-gufo", "pi"))
      failToStart(findChild(svc, "aiLaunchProc"))
      var notifyProc = findChild(svc, "notifyProc")
      compare(notifyProc.running, true)
      verify(notifyProc.command.indexOf("Could not open the AI model") !== -1)
      svc.destroy()
    }

    function test_text_that_starts_with_a_dash_is_not_read_as_an_option() {
      var svc = create("Service.qml")
      var actionProc = findChild(svc, "actionProc")
      verify(svc.submitTimeRequest(15, "unlock-app", "-please", "-app"))
      compare(actionProc.command.slice(-2), ["--target=-app", "--note=-please"])
      actionProc.running = false
      verify(svc.pauseFamily(60, "-dinner"))
      compare(actionProc.command.slice(-1), ["--reason=-dinner"])
      svc.familyState = Object.assign({}, svc.familyState, { isAdmin: true })
      verify(svc.submitPinUnlock("1234", 15, "-alex", "-app"))
      compare(findChild(svc, "pinProc").command.slice(-2), ["--user=-alex", "--target=-app"])
      svc.destroy()
    }

    function test_the_tray_reports_while_the_lock_screen_is_really_showing() {
      var svc = create("Service.qml")
      var overlay = create("Overlay.qml")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": svc }), summon: function(id, json) { overlay.open(json) }, hide: function(id) { overlay.close() } })
      svc.shell = overlay.shell
      var report = findChild(svc, "lockReportProc")
      var timer = findChild(svc, "lockReportTimer")
      verify(report !== null && timer !== null)

      // This is a child's computer.
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: true, isAdmin: false, callerIsChild: true, allowed: false, username: "alex", lockReason: "daily_limit_reached" })
      svc.childHere = true; svc.accountChecked = true
      compare(svc.lockReport, "", "nothing is reported before the lock is drawn")

      // Summoned but not yet drawn: no report until the compositor reveals it.
      var win = findChild(overlay, "overlayWindow")
      verify(win !== null)
      win.contentRevealed = false
      svc.handleWatchLine(JSON.stringify({ event: "lock_overlay", username: "alex", reason: "daily_limit_reached", grace_secs: 15, message: "Time is up" }))
      compare(overlay.opened, true)
      compare(overlay.lockOnScreen, false, "nothing is reported before the lock is drawn")
      compare(svc.lockReport, "")

      // Once drawn: report at once, then every 15 s.
      win.contentRevealed = true
      compare(overlay.lockOnScreen, false)
      prove(overlay, ["one"])
      compare(overlay.lockOnScreen, true)
      compare(svc.lockReport, "shown")
      compare(asked(report), ["--local", "--json", "lock-screen", "shown"])
      compare(timer.running, true)
      compare(timer.interval, 15000)
      compare(timer.repeat, true)
      // The 15 s tick reports again.
      report.running = false
      timer.triggered()
      compare(asked(report), ["--local", "--json", "lock-screen", "shown"])

      // The first tick after a sleep comes before the overlay has checked the lock screen again.
      report.running = false
      svc.lockReportedAt -= 30000
      timer.triggered()
      compare(report.running, false)
      timer.triggered()
      compare(report.running, true)

      // An older vesperctl rejecting the command does not stop later reports.
      report.running = false
      report.exited(2, 0)
      compare(svc.lockReport, "shown")
      compare(timer.running, true)

      // A report that hangs is stopped, and the one it held up goes out at once.
      report.running = true
      timer.triggered()
      compare(report.lastSignal, 9)
      report.running = false
      report.command = []
      report.exited(0, 1)
      compare(asked(report), ["--local", "--json", "lock-screen", "shown"])

      // While it can't be confirmed, the reason goes out instead, once a check has failed.
      const checks = findChild(overlay, "proveTimer"), waiting = ["--local", "--json", "lock-screen", "waiting"]
      const failCheck = function() { if (overlay.helping) checks.triggered(); report.running = false; checks.triggered() }
      report.running = false
      overlay.deskSeen(desk({ active: false }))
      compare(asked(report), waiting.concat("away"))
      overlay.deskSeen(desk())
      compare(svc.lockReport, "", "the check has only begun")
      failCheck()
      compare(asked(report), waiting.concat("not-drawn"))
      draw(overlay, ["one"])
      failCheck()
      compare(asked(report), waiting.concat("no-keyboard"))
      draw(overlay, ["one"])
      checks.triggered()
      overlay.keyboardChanged(true)
      failCheck()
      compare(asked(report), waiting.concat("no-pointer"))

      // A reason never holds up "shown", and waits until one has gone out.
      prove(overlay, ["one"])
      compare(report.lastSignal, 9)
      report.running = false
      report.exited(0, 1)
      compare(asked(report), ["--local", "--json", "lock-screen", "shown"])
      report.lastSignal = 0
      overlay.deskSeen(desk({ inputs: ["m2", "k"] }))
      compare(svc.lockReport, "", "the old reason is over")
      draw(overlay, ["one"])
      checks.triggered()
      overlay.keyboardChanged(true)
      checks.triggered()
      compare([report.lastSignal, report.command[report.command.length - 1]], [0, "shown"])
      report.running = false
      report.exited(0, 0)
      compare(asked(report), waiting.concat("no-pointer"), "the same one again")
      report.running = false
      findChild(overlay, "deskTimer").triggered()
      compare(asked(report), waiting.concat("no-answer"))
      report.running = false
      overlay.deskSeen(desk({ inputs: ["m2", "k"] }))
      prove(overlay, ["one"])
      report.running = false
      report.exited(0, 1)
      compare(asked(report), ["--local", "--json", "lock-screen", "shown"])

      // When the child may continue, the lock closes and reports stop.
      svc.familyState = Object.assign({}, svc.familyState, { allowed: true })
      svc.hideOverlay()
      compare(overlay.lockOnScreen, false)
      compare(svc.lockReport, "")
      compare(timer.running, false)
      overlay.destroy()
      svc.destroy()
    }

    function desk(changes) {
      return Object.assign({ active: true, layout: ["one"], monitors: ["one"], inputs: ["m", "k"], mice: true, keyboards: true }, changes)
    }

    // The same as the watch writes it, on a computer with one monitor.
    function deskLine(inputs) {
      return ["yes", JSON.stringify([{ name: "one", dpmsStatus: true }]), JSON.stringify({ mice: [{ address: inputs[0] }], keyboards: [{ address: inputs[1] }] })].join("\t\t\t")
    }

    function draw(overlay, monitors) { monitors.forEach(function(name) { overlay.lockDrawn(name); overlay.lockDrawn(name) }) }

    // What Hyprland does after a return: draws the helper and the lock, and hands over the keyboard, then the pointer.
    function prove(overlay, monitors) {
      findChild(overlay, "overlayWindow").screen = { name: monitors[0] }
      if (!overlay.desk) { overlay.watchRan(1000); overlay.deskSeen(desk({ monitors: monitors })) }
      overlay.helperDrawn(monitors[0]); overlay.helperDrawn(monitors[0])
      overlay.keyboardChanged(false)
      draw(overlay, monitors)
      overlay.keyboardChanged(true)
      overlay.pointerEntered()
    }

    function lockedOverlay(monitors) {
      Quickshell.screens = monitors.map(function(name) { return { name: name } })
      var overlay = create("Overlay.qml")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": { familyState: Object.assign({}, Model.defaultState(), { managed: true, allowed: false }) } }) })
      overlay.open(JSON.stringify({ mode: "lock", enforced: true }))
      prove(overlay, monitors)
      compare(overlay.lockOnScreen, true)
      return overlay
    }

    function test_the_lock_screen_is_checked_again_whenever_the_desktop_changes_data() {
      return [
        { tag: "back on the screen", seen: [{ active: false }, {}] },
        { tag: "back before anyone noticed", seen: [{ inputs: ["m2", "k2"] }] },
        { tag: "mouse plugged in", seen: [{ inputs: ["m", "k", "m2"] }] },
        { tag: "monitor on", seen: [{ monitors: ["one", "two"] }] }
      ]
    }

    function test_the_lock_screen_is_checked_again_whenever_the_desktop_changes(data) {
      var overlay = lockedOverlay(["one"])
      overlay.deskSeen(desk())
      compare(overlay.lockOnScreen, true, "nothing changed")
      data.seen.forEach(function(d) { overlay.deskSeen(desk(d)); compare(overlay.lockOnScreen, false) })
      compare(overlay.helping, true)
      overlay.destroy()
    }

    function test_the_lock_screen_is_checked_again_after_omarchys_own_lock_data() {
      return [{ tag: "0.18.19", waits: false }, { tag: "", waits: false }, { tag: "0.18.20", waits: true }, { tag: "0.19.0", waits: true }]
    }

    function test_the_lock_screen_is_checked_again_after_omarchys_own_lock(data) {
      var overlay = lockedOverlay(["one"])
      var state = Object.assign({}, overlay.famState, { daemonVersion: data.tag })
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": { familyState: state } }) })
      compare(overlay.lockOnScreen, true)
      overlay.deskSeen(desk({ locked: true }))
      compare(overlay.lockOnScreen, !data.waits, "an older vesperd still needs the reports")
      overlay.deskSeen(desk({ locked: true, monitors: [] }))
      overlay.deskSeen(desk({ locked: true }))
      compare(overlay.helping, !data.waits, "the display woke")
      if (data.waits) {
        overlay.deskSeen(desk())
        compare([overlay.lockOnScreen, overlay.helping], [false, true], "Omarchy's lock is gone")
        prove(overlay, ["one"])
        compare(overlay.lockOnScreen, true)
      }
      overlay.destroy()
    }

    function test_the_lock_screen_counts_only_with_everything_in_place_data() {
      return [
        { tag: "all", ok: true },
        { tag: "one monitor not drawn", drawn: ["one"], ok: false },
        { tag: "that monitor is off", drawn: ["one"], desk: { monitors: ["one"] }, ok: true },
        { tag: "no keyboard focus", keyboard: false, ok: false },
        { tag: "computer without a keyboard", keyboard: false, desk: { inputs: ["m2"], keyboards: false }, ok: true },
        { tag: "pointer elsewhere", pointer: false, ok: false },
        { tag: "computer without a mouse", pointer: false, desk: { inputs: ["k2"], mice: false }, ok: true }
      ]
    }

    function test_the_lock_screen_counts_only_with_everything_in_place(data) {
      var overlay = lockedOverlay(["one", "two"])
      overlay.deskSeen(desk({ active: false }))
      overlay.deskSeen(desk(Object.assign({ monitors: ["one", "two"], inputs: ["m2", "k2"] }, data.desk)))
      var drawn = data.drawn || ["one", "two"]
      overlay.helperDrawn("one"); overlay.helperDrawn("one")
      // What arrives while the helper is open doesn't count.
      overlay.keyboardChanged(true)
      overlay.pointerEntered()
      draw(overlay, drawn)
      if (overlay.helping) findChild(overlay, "proveTimer").triggered()
      compare(overlay.helping, false)
      compare(overlay.lockOnScreen, false, "nothing new yet")
      if (data.keyboard !== false) overlay.keyboardChanged(true)
      if (data.pointer !== false) overlay.pointerEntered()
      compare(overlay.lockOnScreen, data.ok)
      overlay.destroy()
    }

    // Hyprland can go without answering for minutes on a busy computer, and the shell can stall and then read many
    // lines at once, as here. The watch goes on meanwhile, but stands still while the computer sleeps.
    function test_the_lock_screen_is_checked_again_after_sleep_but_not_after_slow_answers() {
      var overlay = lockedOverlay(["one"])
      var watch = findChild(overlay, "deskWatch").stdout, timer = findChild(overlay, "deskTimer")
      var uptime = overlay.watchRanAt
      var read = function(seconds, rest) { uptime += seconds; watch.read(uptime.toFixed(2) + " " + rest) }
      var answer = deskLine(["m", "k"]), none = "yes\t\t\t"
      read(2, answer)
      compare(overlay.lockOnScreen, true)
      for (const turns of [14, 5]) {
        for (var i = 0; i < turns; i++) read(6, none)
        timer.triggered()
        compare(overlay.lockOnScreen, false, "no answer for a while")
        read(6, answer)
        compare([overlay.lockOnScreen, overlay.helping], [true, false], "only slow")
      }

      // The watch gives up on a call that hangs, before the wait looks like sleep. The rest of a turn takes a few seconds.
      var limit = /\/timeout (\d+) \/usr\/bin\/hyprctl/.exec(findChild(overlay, "deskWatch").command[2])
      read(Number(limit && limit[1]) + 5, none)
      read(6, answer)
      compare([limit !== null, overlay.lockOnScreen, overlay.helping], [true, true, false], "one hung call")

      // Something new after slow answers still counts.
      read(6, none)
      read(6, deskLine(["m2", "k2"]))
      compare([overlay.lockOnScreen, overlay.helping], [false, true], "away and back meanwhile")
      prove(overlay, ["one"])
      compare(overlay.lockOnScreen, true)

      // After sleep, also when Hyprland doesn't answer at first.
      read(30, none)
      read(6, none)
      compare(overlay.helping, false)
      read(6, deskLine(["m2", "k2"]))
      compare([overlay.lockOnScreen, overlay.helping], [false, true], "asleep")
      prove(overlay, ["one"])
      read(2, deskLine(["m2", "k2"]))
      compare(overlay.lockOnScreen, true, "once is enough")
      overlay.destroy()
    }

    function test_the_lock_screen_is_checked_again_when_a_monitor_leaves() {
      var two = { layout: ["one", "two"], monitors: ["one", "two"] }
      var overlay = lockedOverlay(["one"])
      overlay.deskSeen(desk(two))
      compare(overlay.lockOnScreen, false, "plugged in")
      prove(overlay, ["one", "two"])
      overlay.deskSeen(desk(Object.assign({}, two, { monitors: ["one"] })))
      compare(overlay.lockOnScreen, true, "only asleep")
      overlay.deskSeen(desk())
      compare(overlay.lockOnScreen, false, "it may have had the keyboard")
      prove(overlay, ["one"])
      overlay.deskSeen(desk({ layout: [], monitors: [] }))
      compare(overlay.lockOnScreen, true, "nothing left to check")
      overlay.destroy()
    }

    // The form's monitor sleeps while the other is on. That one shows a solid cover, so the reports may go on.
    function test_a_lit_monitor_is_checked_while_the_forms_sleeps() {
      var overlay = lockedOverlay(["one", "two"]), timer = findChild(overlay, "proveTimer")
      var pin = itemsWhere(overlay, item => item.password === true)[0]
      var both = { layout: ["one", "two"], monitors: ["one", "two"] }, lit = Object.assign({}, both, { monitors: ["two"] })
      var form = findChild(overlay, "overlayWindow")
      overlay.showPinForm = true
      overlay.deskSeen(desk(Object.assign({}, both, { active: false })))
      overlay.deskSeen(desk(lit))
      // The sleeping monitor draws nothing, so the helper closes by itself.
      timer.triggered()
      overlay.keyboardChanged(true)
      overlay.pointerEntered()
      overlay.lockDrawn("two")
      compare(overlay.lockOnScreen, false, "the desktop may still be on the lit monitor")
      overlay.lockDrawn("two")
      compare(overlay.lockOnScreen, true)
      for (const missing of ["keyboard", "pointer"]) {
        overlay.prove()
        timer.triggered()
        draw(overlay, ["two"])
        if (missing !== "keyboard") overlay.keyboardChanged(true)
        if (missing !== "pointer") overlay.pointerEntered()
        compare(overlay.lockOnScreen, false, "no " + missing)
        overlay.keyboardChanged(true)
        overlay.pointerEntered()
        compare(overlay.lockOnScreen, true)
      }

      // It wakes: everything is checked again, and the form is as it was.
      overlay.deskSeen(desk(both))
      compare([overlay.lockOnScreen, overlay.helping], [false, true])
      compare([form.screen.name, form.shown, overlay.showPinForm, pin.visible], ["one", true, true, true])
      prove(overlay, ["one", "two"])
      compare(overlay.lockOnScreen, true)
      overlay.destroy()
    }

    // Typing in the PIN form. The test's window stands in for the lock's.
    function pinForm(monitors) {
      var overlay = lockedOverlay(monitors)
      var field = itemsWhere(overlay, item => item.password === true)[0]
      overlay.showPinForm = true
      field.forceActiveFocus()
      keyClick("1")
      compare(field.text, "1")
      return { overlay: overlay, field: field }
    }

    function test_the_pin_field_keeps_its_focus_when_the_desktop_leaves_the_screen() {
      var form = pinForm(["one"])
      var win = harness.Window.window
      win.visible = false
      tryCompare(harness.Window, "active", false)
      keyClick("2")
      compare(form.field.text, "12")
      win.visible = true
      tryCompare(harness.Window, "active", true)
      form.overlay.destroy()
    }

    function test_typing_in_another_lock_window_reaches_the_pin_field_data() { return [{ tag: "cover" }, { tag: "helper" }] }

    function test_typing_in_another_lock_window_reaches_the_pin_field(data) {
      var form = pinForm(["one", "two"])
      var windows = Array.from(form.overlay.resources).find(item => item.count === 2 && item.objectAt(0).objectName === data.tag)
      // Each window remembers its own focus, as these do.
      form.overlay.parent = formWindow
      windows.objectAt(1).parent = coverWindow
      form.field.forceActiveFocus()
      windows.objectAt(1).children[0].forceActiveFocus()
      compare(form.field.activeFocus, false)
      keyClick("2")
      compare(form.field.text, "12")

      // vesperd reads a child's PIN itself, but once it stopped waiting, Enter opens the box again from here too.
      var opened = 0
      form.overlay.shell = ({ services: ({ "dev.deusvult.vesper": {
        familyState: Object.assign({}, Model.defaultState(), { managed: true, allowed: false, callerIsChild: true, readsPin: true }),
        openPinBox: function() { opened += 1 }, closePinBox: function() {}, tellPinBox: function() { fail("nobody typed this") }
      } }) })
      keyClick(Qt.Key_Return)
      compare(opened, 1, "the box is open already")
      form.overlay.pinWaits = true
      keyClick(Qt.Key_Return)
      compare([opened, form.overlay.pinWaits], [2, false])
      for (const key of [Qt.Key_3, Qt.Key_A, Qt.Key_Shift]) {
        form.overlay.pinWaits = true
        keyClick(key)
        compare([opened, form.overlay.pinWaits], [3, false])
        opened = 2
      }

      // While Qt moves its focus from one of these windows to the next, no item gets the keys.
      form.overlay.pinWaits = true
      coverWindow.focus = false
      compare(harness.Window.activeFocusItem, harness.Window.contentItem)
      keyClick(Qt.Key_Enter, Qt.KeypadModifier)
      compare([opened, form.overlay.pinWaits], [3, false])

      // A button keeps its own Enter.
      form.overlay.pinWaits = true
      itemsWhere(form.overlay, item => item.focusable === true && item.visible).pop().forceActiveFocus()
      keyClick(Qt.Key_Return)
      compare([opened, form.overlay.pinWaits], [3, true])
      form.overlay.destroy()
    }

    function test_a_desktop_without_input_devices_is_still_coming_back() {
      var overlay = lockedOverlay(["one"])
      var none = { inputs: [], mice: false, keyboards: false }
      for (var i = 0; i < 4; i++) { overlay.deskSeen(desk(none)); compare(overlay.lockOnScreen, false); compare(overlay.helping, false) }
      // They stay away: a computer that has none.
      overlay.deskSeen(desk(none))
      compare(overlay.helping, true)
      overlay.helperDrawn("one"); overlay.helperDrawn("one")
      draw(overlay, ["one"])
      compare(overlay.lockOnScreen, true)
      overlay.deskSeen(desk(none))
      compare(overlay.lockOnScreen, true)
      overlay.deskSeen(desk())
      compare(overlay.lockOnScreen, false, "plugged in")
      overlay.destroy()
    }

    function test_nothing_is_reported_while_the_desktop_cannot_be_read() {
      var overlay = lockedOverlay(["one"])
      var watch = findChild(overlay, "deskWatch"), timer = findChild(overlay, "deskTimer")
      compare([watch.running, timer.running], [true, true])
      watch.stdout.read("1002.5 yes\t\t\thyprctl: no answer")
      compare(overlay.lockOnScreen, true, "one failed call")
      timer.triggered()
      compare(overlay.lockOnScreen, false)
      compare(watch.running, true, "goes on asking")
      overlay.deskSeen(desk())
      compare(overlay.lockOnScreen, true, "late, but nothing changed")
      timer.triggered()
      var reports = 0
      overlay.famService.setLockScreenShowing = function(on) { if (on) reports += 1 }
      overlay.deskSeen(desk({ inputs: ["m2", "k2"] }))
      compare([overlay.lockOnScreen, reports], [false, 0], "away and back meanwhile")
      overlay.destroy()
    }

    function test_a_monitor_change_restarts_an_open_helper() {
      var overlay = lockedOverlay(["one", "two"])
      overlay.deskSeen(desk({ monitors: ["one", "two"], inputs: ["m2", "k2"] }))
      overlay.helperDrawn("one"); overlay.helperDrawn("one")
      overlay.deskSeen(desk({ monitors: ["one"], inputs: ["m2", "k2"] }))
      compare(overlay.helping, true)
      compare(overlay.helperFrames, 0)
      // A sleeping monitor that leaves counts too.
      overlay.helperDrawn("one")
      overlay.deskSeen(desk({ layout: [], monitors: ["one"], inputs: ["m2", "k2"] }))
      compare(overlay.helperFrames, 0)
      overlay.destroy()
    }

    function test_every_other_output_is_covered() {
      var overlay = lockedOverlay(["one", "two"])
      var covers = Array.from(overlay.resources).find(item => item.count === 2 && item.objectAt(0).objectName === "cover")
      var shown = () => [covers.objectAt(0).shown, covers.objectAt(1).shown]
      compare(shown(), [false, true], "the form is on the first")
      compare(covers.objectAt(1).shownKeyboardFocus, WlrKeyboardFocus.Exclusive, "no program can take the keyboard")
      findChild(overlay, "overlayWindow").backingWindowVisible = false
      compare(shown(), [true, true], "the form is moving to another monitor")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": { familyState: Object.assign({}, Model.defaultState(), { managed: true, allowed: true }) } }) })
      compare(shown(), [false, false])
      overlay.destroy()
    }

    // The new monitor shows a program, and Hyprland gives that the keyboard. The watch asks Hyprland only once a second,
    // so the cover doesn't wait for its answer.
    function test_a_monitor_plugged_in_during_a_lock_is_covered_at_once() {
      var overlay = lockedOverlay(["one"])
      Quickshell.screens = [{ name: "one" }, { name: "two" }]
      var covers = Array.from(overlay.resources).find(item => item.count === 2 && item.objectAt(0).objectName === "cover")
      var cover = covers.objectAt(1)
      compare([cover.shown, cover.shownKeyboardFocus], [true, WlrKeyboardFocus.Exclusive], "before the watch knows")
      overlay.deskSeen(desk({ layout: ["one", "two"], monitors: ["one", "two"], real: 2 }))
      compare([cover.shown, cover.shownKeyboardFocus], [true, WlrKeyboardFocus.Exclusive], "and after")
      // Nothing is reported until the new monitor shows the lock too.
      compare(overlay.lockOnScreen, false)
      overlay.helperDrawn("one"); overlay.helperDrawn("one")
      draw(overlay, ["one"])
      overlay.keyboardChanged(true)
      overlay.pointerEntered()
      compare(overlay.lockOnScreen, false)
      draw(overlay, ["two"])
      overlay.keyboardChanged(true)
      overlay.pointerEntered()
      compare(overlay.lockOnScreen, true)
      overlay.destroy()
    }

    function test_covers_wait_until_the_monitors_are_known() {
      Quickshell.screens = [{ name: "one" }, { name: "two" }]
      var overlay = create("Overlay.qml")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": { familyState: Object.assign({}, Model.defaultState(), { managed: true, allowed: false }) } }) })
      findChild(overlay, "overlayWindow").screen = { name: "one" }
      overlay.open(JSON.stringify({ mode: "lock", enforced: true }))
      var covers = Array.from(overlay.resources).find(item => item.count === 2 && item.objectAt(0).objectName === "cover")
      compare(covers.objectAt(1).shown, false)
      findChild(overlay, "answerTimer").triggered()
      compare(covers.objectAt(1).shown, true, "no answer")
      overlay.answerLate = false
      compare(covers.objectAt(1).shown, false)
      overlay.deskSeen(desk({ monitors: ["one", "two"] }))
      compare(covers.objectAt(1).shown, true)
      overlay.destroy()
    }

    function test_the_lock_screen_takes_the_keyboard_back() {
      var overlay = lockedOverlay(["one"]), screen = findChild(overlay, "overlayWindow"), timer = findChild(overlay, "askTimer")
      var busy = findChild(overlay, "keyboardBusy"), pin = itemsWhere(overlay, item => item.placeholderText === "pin.placeholder")[0]
      var claim = () => screen.shownKeyboardFocus, now = desk()
      // Real frames would come in between. These stand for a frame begun before the step and one begun after it.
      var draw = function(expected) { overlay.askFrames = 0; overlay.askDrawn(); compare(claim(), expected, "too early"); overlay.askDrawn() }
      overlay.keyboardChanged(true)
      overlay.deskSeen(now)
      prove(overlay, ["one"])
      overlay.askFrames = 2
      overlay.showPinForm = true
      pin.text = "48"
      compare([timer.running, claim(), busy.visible], [false, WlrKeyboardFocus.Exclusive, false])

      // Another window took it. Hyprland gives it to the form when that drops its claim and makes it anew.
      overlay.keyboardChanged(false)
      for (var i = 0; i < 2; i++) {
        compare([timer.running, timer.interval, busy.visible], [true, 200, true])
        timer.triggered()
        // Only while frames are drawn: otherwise Hyprland would hear of the dropped claim, and not of the new one.
        draw(WlrKeyboardFocus.Exclusive)
        compare([claim(), pin.text], [WlrKeyboardFocus.OnDemand, ""])
        draw(WlrKeyboardFocus.OnDemand)
        compare(claim(), WlrKeyboardFocus.Exclusive, "until it is back")
      }
      overlay.keyboardChanged(true)
      compare([timer.running, busy.visible], [false, false])

      // On a slow computer it comes back when the next try is already under way. That would give it away again.
      overlay.keyboardChanged(false)
      timer.triggered()
      overlay.keyboardChanged(true)
      draw(WlrKeyboardFocus.Exclusive)
      compare(claim(), WlrKeyboardFocus.Exclusive)

      // vesperd reads a child's PIN by itself, whichever window has the keyboard.
      overlay.keyboardChanged(false)
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": { familyState: Object.assign({}, Model.defaultState(), { managed: true, allowed: false, callerIsChild: true, readsPin: true }), openPinBox: () => {}, closePinBox: () => {}, pinBoxDigits: 2 } }) })
      compare([timer.running, busy.visible], [true, false])
      overlay.keyboardChanged(true)

      // The rule that keeps the lock in front is new, as after a reload: Hyprland must sort the windows again.
      overlay.deskSeen(Object.assign({}, now, { ruleIsNew: true }))
      overlay.keyboardChanged(true)
      draw(WlrKeyboardFocus.Exclusive)
      compare([overlay.helping, claim()], [false, WlrKeyboardFocus.OnDemand])
      draw(WlrKeyboardFocus.OnDemand)
      timer.triggered()
      compare([timer.running, claim()], [false, WlrKeyboardFocus.Exclusive])
      overlay.askFrames = 2

      // A claim that is dropped when the frames stop is made anew all the same.
      overlay.keyboardChanged(false)
      timer.triggered()
      draw(WlrKeyboardFocus.Exclusive)
      compare([timer.running, claim()], [true, WlrKeyboardFocus.OnDemand])
      timer.triggered()
      compare(claim(), WlrKeyboardFocus.Exclusive, "never dropped for long, even without frames")
      overlay.keyboardChanged(true)
      overlay.askFrames = 2
      compare(timer.running, false)

      // Omarchy's own lock and another console have the keyboard rightly.
      overlay.keyboardChanged(false)
      for (const away of [{ locked: true }, { active: false }]) {
        overlay.deskSeen(Object.assign({}, now, away))
        compare(timer.running, false)
      }
      overlay.destroy()
    }

    function test_a_new_rule_for_the_lock_keeps_the_pin_that_is_being_typed() {
      var overlay = lockedOverlay(["one"]), pin = itemsWhere(overlay, item => item.placeholderText === "pin.placeholder")[0]
      var isNew = desk({ ruleIsNew: true })
      overlay.showPinForm = true
      pin.text = "48"
      overlay.deskSeen(isNew)
      compare([overlay.helping, overlay.wanted, overlay.lockOnScreen, pin.text], [false, true, true, "48"])

      // A lock that isn't proven yet needs the helper, which sorts the windows too. A claim made anew while it is open
      // would give the form the keyboard before that counts.
      overlay.wanted = false
      overlay.prove()
      overlay.deskSeen(isNew)
      compare([overlay.helping, overlay.wanted], [true, false])
      prove(overlay, ["one"])
      compare(overlay.lockOnScreen, true)
      overlay.destroy()
    }

    function test_any_key_opens_the_pin_box_again_data() {
      return [{ tag: "digit", key: Qt.Key_4, focus: "field" }, { tag: "keypad digit", key: Qt.Key_4, with: Qt.KeypadModifier, focus: "field" },
        { tag: "letter", key: Qt.Key_A, focus: "field" }, { tag: "Shift", key: Qt.Key_Shift, focus: "field" }, { tag: "Backspace", key: Qt.Key_Backspace, focus: "field" },
        { tag: "digit on a button", key: Qt.Key_4, focus: "button" }, { tag: "digit while Qt moves its focus", key: Qt.Key_4, focus: "nothing" }]
    }
    function test_any_key_opens_the_pin_box_again(data) {
      var svc = create("Service.qml")
      var overlay = create("Overlay.qml")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: true, callerIsChild: true, allowed: false, username: "alex", phoneCanApprove: true, readsPin: true })
      var shown = text => itemsWhere(overlay, item => item.visible && item.text === text)[0]
      var box = itemsWhere(overlay, item => item.password === true)[0]
      var note = itemsWhere(overlay, item => item.placeholderText === "request.notePlaceholder")[0]
      var proc = Array.from(svc.resources).find(item => item.objectName === "pinBoxProc")
      var told = entry => proc.stdout.read(JSON.stringify({ type: "ok", data: { kind: "pin_entry", payload: entry } }))
      var ends = () => { proc.stdout.read(JSON.stringify({ type: "error", code: "pin_not_configured", message: "No PIN yet." })); proc.running = false; proc.exited(0, 0) }
      var lockWindow = createTemporaryQmlObject("import QtQuick; FocusScope {}", harness)
      overlay.parent = lockWindow
      overlay.open(JSON.stringify({ mode: "lock", reason: "daily_limit_reached", enforced: true }))
      shown("pin.openInstead").clicked()
      box.forceActiveFocus()
      wait(0)
      ends()
      verify(shown("pin.again") && !box.visible)
      if (data.focus === "button") shown("pin.again").forceActiveFocus()
      if (data.focus === "nothing") lockWindow.focus = false

      keyClick(Qt.Key_Escape)
      compare([overlay.opened, overlay.showPinForm, proc.running, overlay.pinWaits], [true, true, false, true], "Escape opens no box and closes no lock")
      keyClick(data.key, data.with || Qt.NoModifier)
      compare([proc.running, overlay.pinWaits, shown("pin.again")], [true, false, undefined])
      told({ state: "reading", digits: 0 })
      compare([box.visible, box.text], [true, ""], "that key is no part of the PIN")

      // A button keeps its own keys, and a note for a parent is typed as usual.
      ends()
      shown("request.section").forceActiveFocus()
      keyClick(Qt.Key_Return)
      compare([proc.running, overlay.pinWaits, overlay.showPinForm], [false, true, false])
      note.forceActiveFocus()
      keyClick("4")
      keyClick(Qt.Key_Shift)
      compare([note.text, proc.running, overlay.pinWaits], ["4", false, true])
      overlay.destroy()
      svc.destroy()
    }

    // The form can lose the keyboard while vesperd reads the PIN. The digits are still there, and nothing asks to wait.
    function test_the_pin_box_doesnt_need_the_keyboard_while_vesperd_reads() {
      var overlay = lockedOverlay(["one"]), told = [], opened = 0
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": {
        familyState: Object.assign({}, Model.defaultState(), { managed: true, allowed: false, callerIsChild: true, readsPin: true }),
        pinBox: "reading", pinBoxDigits: 2, openPinBox: function() { opened += 1 }, closePinBox: function() {}, tellPinBox: function(wish) { told.push(wish) }
      } }) })
      var pin = itemsWhere(overlay, item => item.placeholderText === "pin.placeholder")[0]
      overlay.showPinForm = true
      compare([opened, pin.readOnly, pin.text.length], [1, true, 2])
      overlay.typedHere = true
      overlay.typedHere = false
      compare([pin.text.length, findChild(overlay, "keyboardBusy").visible, findChild(overlay, "askTimer").running], [2, false, true])
      keyClick("7")
      compare(pin.text.length, 2)

      // Once it stopped waiting, Enter opens the box again, even while Qt moves its focus and no item gets the keys.
      overlay.pinWaits = true
      var lockWindow = createTemporaryQmlObject("import QtQuick; FocusScope {}", harness)
      overlay.parent = lockWindow
      pin.forceActiveFocus()
      lockWindow.focus = false
      compare(harness.Window.activeFocusItem, harness.Window.contentItem)
      keyClick(Qt.Key_Return)
      compare([opened, overlay.pinWaits, told], [2, false, []])
      overlay.destroy()
    }

    // The desktop gets no keys while vesperd reads them. The tray keeps it awake and lights a dark screen.
    function test_a_key_for_vesperd_wakes_the_desktop() {
      var svc = create("Service.qml")
      var overlay = create("Overlay.qml")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: true, callerIsChild: true, allowed: false, username: "alex", phoneCanApprove: true, readsPin: true })
      var proc = Array.from(svc.resources).find(item => item.objectName === "pinBoxProc")
      var awake = findChild(overlay, "idleInhibitor")
      var reads = digits => proc.stdout.read(JSON.stringify({ type: "ok", data: { kind: "pin_entry", payload: { state: "reading", digits: digits } } }))
      var lit = () => Quickshell.detached.filter(command => command === "omarchy-brightness-display on").length
      overlay.open(JSON.stringify({ mode: "lock", reason: "daily_limit_reached", enforced: true }))
      itemsWhere(overlay, item => item.visible && item.text === "pin.openInstead")[0].clicked()
      Quickshell.detached = []
      reads(0)
      compare([awake.enabled, lit()], [false, 0], "nobody pressed a key yet")
      verify(awake.window === findChild(overlay, "overlayWindow"))
      reads(0)
      compare([awake.enabled, lit()], [true, 1], "a key that is no digit")
      for (var digits = 1; digits <= 6; digits++) reads(digits)
      compare([awake.enabled, lit()], [true, 1], "one command for keys at once")

      // The screen can go dark while someone types, so the command comes again, but at most once a second.
      Quickshell.detached = []
      var start = Date.now()
      for (var i = 0; i < 12; i++) { wait(500); reads(i % 7) }
      verify(lit() > 1 && lit() <= (Date.now() - start) / 1000, lit() + " commands")
      compare(awake.enabled, true)
      findChild(overlay, "pinKeyTimer").interval = 50
      tryCompare(awake, "enabled", false)
      overlay.destroy()
      svc.destroy()
    }

    // After a while without a key vesperd gives the keyboard back. A lock screen asks for it again by itself, because
    // the next key could go to a menu. Another window can be closed, so it waits for a key.
    function test_the_pin_box_comes_back_on_a_lock_screen_data() {
      return [{ tag: "lock", held: true }, { tag: "blocked app", held: false }]
    }
    function test_the_pin_box_comes_back_on_a_lock_screen(data) {
      var svc = create("Service.qml")
      var overlay = create("Overlay.qml")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": svc }), hide: function(id) { overlay.close() } })
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: true, callerIsChild: true, allowed: !data.held, username: "alex", phoneCanApprove: true, readsPin: true })
      var shown = text => itemsWhere(overlay, item => item.visible && item.text === text)[0]
      var box = itemsWhere(overlay, item => item.password === true)[0]
      var proc = Array.from(svc.resources).find(item => item.objectName === "pinBoxProc")
      var retry = Array.from(overlay.resources).find(item => item.objectName === "pinRetry")
      var told = state => proc.stdout.read(JSON.stringify({ type: "ok", data: { kind: "pin_entry", payload: { state: state, digits: 0 } } }))
      overlay.open(JSON.stringify(data.held ? { mode: "lock", reason: "daily_limit_reached", enforced: true } : { mode: "app_blocked", appKey: "steam:413150", appLabel: "Stardew Valley" }))
      if (!overlay.showPinForm) shown("pin.openInstead").clicked()
      compare(overlay.held, data.held)
      for (var i = 0; i < 3; i++) {
        told("reading")
        compare([box.visible, retry.running], [true, false])
        told("waited")
        proc.running = false
        proc.exited(0, 0)
        compare([box.visible, retry.running, !!shown("pin.starting"), !!shown("pin.again"), !!shown("pin.usePhone")], [false, data.held, data.held, !data.held, false])
        if (data.held) { compare(retry.interval, 500); retry.triggered() }
        else if (i < 2) shown("pin.again").clicked()
        compare(proc.running, data.held || i < 2)
      }
      box.forceActiveFocus()
      wait(0)
      keyClick(Qt.Key_Escape)
      compare([overlay.opened, proc.running], [data.held, data.held], "Escape closes only what isn't a lock")
      if (data.held) {
        shown("request.section").clicked()
        compare([proc.running, retry.running], [false, false], "not while the form is closed")
      }
      overlay.destroy()
      svc.destroy()
    }

    // Hyprland throws the rules away with every reload. Someone who reloads all the time must not have the lock's claim
    // on the keyboard dropped as often.
    function test_a_reload_of_hyprlands_settings_sets_the_rules_again_at_once() {
      var overlay = lockedOverlay(["one"]), rearm = findChild(overlay, "rearm")
      var event = name => Hyprland.rawEvent({ name: name, data: "" })
      event("openlayer")
      compare(rearm.running, false)
      event("configreloaded")
      compare(rearm.running, true)
      verify(rearm.command.join(" ").includes(overlay.frontRule))

      // A second reload may have come after the rules were set.
      event("configreloaded")
      rearm.running = false
      rearm.exited(0, 0)
      compare(rearm.running, true)
      rearm.running = false
      rearm.exited(0, 0)
      compare(rearm.running, false, "once more is enough")

      rearm.stdout.read("ok")
      compare([overlay.wanted, overlay.helping, overlay.lockOnScreen], [false, false, true], "the lock is still in front")
      rearm.stdout.read("new")
      compare([overlay.wanted, overlay.helping, overlay.lockOnScreen], [true, false, true], "something opened in front of it")
      overlay.wanted = false
      overlay.prove()
      overlay.helping = false
      rearm.stdout.read("new")
      compare([overlay.wanted, overlay.helping], [false, true], "not checked yet")

      // Without a lock there are no rules.
      event("configreloaded")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": { familyState: Object.assign({}, Model.defaultState(), { managed: true, allowed: true }) } }) })
      event("configreloaded")
      rearm.stdout.read("new")
      rearm.running = false
      rearm.exited(0, 0)
      event("configreloaded")
      compare([rearm.running, overlay.helping], [false, false])
      overlay.destroy()
    }

    function test_a_lock_that_is_announced_again_keeps_what_was_typed() {
      var overlay = lockedOverlay(["one"])
      var field = placeholder => itemsWhere(overlay, item => item.placeholderText === placeholder)[0]
      overlay.showPinForm = true
      field("pin.placeholder").text = "48"
      field("request.notePlaceholder").text = "Homework"
      overlay.open(JSON.stringify({ mode: "lock", reason: "daily_limit_reached", message: "Time is up", graceSecs: 15, enforced: true }))
      compare([field("pin.placeholder").text, field("request.notePlaceholder").text, overlay.showPinForm], ["48", "Homework", true])
      compare([overlay.message, overlay.graceRemaining], ["Time is up", 15])
      overlay.destroy()
    }

    // Hyprland gives a program that had the keyboard last both that and the pointer, whatever the lock claims, unless a
    // rule says no program may have them.
    function test_no_program_gets_the_keyboard_or_the_mouse_during_a_lock_and_one_gets_them_back_after_it() {
      var overlay = lockedOverlay(["one"]), drop = findChild(overlay, "dropRule"), again = findChild(overlay, "dropAgain")
      var family = allowed => ({ services: ({ "dev.deusvult.vesper": { familyState: Object.assign({}, Model.defaultState(), { managed: true, allowed: allowed }) } }) })
      var leaving = findChild(overlay, "leavingWindow"), timer = findChild(overlay, "leavingTimer")
      var rule = findChild(overlay, "deskWatch").command[2].match(/hl\.window_rule\(\{[^}]*match = \{ class = "([^"]*)" \}[^}]*no_focus = true \}\) (\w+):set_enabled\(true\)/)
      verify(rule)
      for (const program of ["foot", "org.gnome.Nautilus", ""]) verify(new RegExp("^(" + rule[1] + ")$").test(program), program)
      verify(drop.command.join(" ").includes(rule[2] + ":set_enabled(false)"))
      // Hyprland ignores the rule for a fullscreen program.
      verify(new RegExp('hl\\.on\\("monitor\\.added", function\\(\\) if ' + rule[2] + ' and ' + rule[2] + ':is_enabled\\(\\) then for .*hl\\.get_windows\\(\\).*fullscreen_state\\(\\{ internal = 0,').test(findChild(overlay, "deskWatch").command[2]))

      // Hyprland forgets the rule when its settings are reloaded, but not what is set on each window.
      var hides = 'set_prop({ prop = "no_focus", value = "1"', shows = 'set_prop({ prop = "no_focus", value = "unset"', sets = findChild(overlay, "deskWatch").command[2]
      compare(sets.split(hides).length, 3, "at once, and when a program opens")
      verify(/hl\.on\("window\.open", function\(\) if vesper_away and vesper_away:is_enabled\(\) then /.test(sets))
      verify(sets.slice(sets.indexOf("dev-deusvult-vesper-leaving"), sets.indexOf("monitor.added")).includes(shows))
      verify(drop.command.join(" ").includes(shows))
      // Its handlers are gone then too, so the shell does the same, but never for a lock that is over.
      // A program that opens window after window starts only one hyprctl at a time.
      var event = name => Hyprland.rawEvent({ name: name, data: "" })
      var ends = process => { process.running = false; process.exited(0, 0) }
      var answers = [["openwindow", findChild(overlay, "hideNew"), hides], ["monitoradded", findChild(overlay, "shrinkNew"), "fullscreen_state({ internal = 0,"]]
      event("activewindow")
      for (const [name, answer, does] of answers) {
        compare(answer.running, false)
        event(name)
        compare([answer.running, answer.again], [true, false])
        verify(answer.command.join(" ").includes("if vesper_over ~= " + overlay.lockNumber + " then ") && answer.command.join(" ").includes(does))
        for (var i = 0; i < 20; i++) event(name)
        ends(answer)
        compare(answer.running, true, "once more, for what came meanwhile")
        ends(answer)
        compare(answer.running, false, "and no more than that")
        event(name)
        event(name)
      }

      // Hyprland looks for a program to give the keyboard to when a window like the lock closes, and by then the rule
      // must be off. So one more window opens and closes, whatever hyprctl does.
      compare([leaving.shown, timer.running], [false, false])
      overlay.shell = family(true)
      compare([overlay.opened && overlay.held, leaving.shown, leaving.shownKeyboardFocus], [false, true, WlrKeyboardFocus.Exclusive])
      for (const [name, answer] of answers) {
        ends(answer)
        event(name)
        compare(answer.running, false, "not after the lock")
      }
      verify(timer.running && timer.interval <= 10000)
      timer.triggered()
      compare([leaving.shown, timer.running], [false, false], "even if it is never drawn")
      again.triggered()
      compare(leaving.shown, false, "once is enough, someone may be typing")
      // A new lock at that moment keeps the keyboard.
      overlay.shell = family(false)
      overlay.open(JSON.stringify({ mode: "lock", enforced: true }))
      overlay.shell = family(true)
      compare(leaving.shown, true)
      overlay.shell = family(false)
      overlay.open(JSON.stringify({ mode: "lock", enforced: true }))
      compare(leaving.shown, false)
      overlay.destroy()
    }

    // The rules can be switched off during a lock: by the last window of one that has just ended, or by a program.
    function test_the_watch_turns_the_rules_on_again_during_a_lock() {
      var overlay = lockedOverlay(["one"])
      var lua = findChild(overlay, "deskWatch").command[2].match(/repl if (.*?) then /)[1]
      var condition = lua.replace(/~=/g, "!==").replace(/\bnot\b/g, "!").replace(/\band\b/g, "&&").replace(/\bor\b/g, "||").replace(/:is_enabled\(\)/g, ".on")
      var sets = new Function("vesper_over", "vesper_front", "vesper_away", "return !!(" + condition + ")")
      var on = { on: true }, off = { on: false }, now = overlay.lockNumber
      compare(sets(undefined, undefined, undefined), true, "the first time, or after a reload")
      compare(sets(undefined, on, on), false, "nothing to do")
      compare(sets(undefined, on, off), true, "programs could get the keyboard")
      compare(sets(undefined, off, on), true, "the lock could be behind")
      compare(sets(undefined, on, undefined), true, "an older Vesper set only the front rule")
      compare(sets(now - 1, on, off), true, "the last lock is over, this one isn't")
      compare([sets(now, on, off), sets(now, off, off)], [false, false], "this one is over")
      overlay.destroy()
    }

    // A shell that ended during a lock, and doesn't open it again, must not leave the programs without a keyboard.
    function test_a_shell_that_starts_without_a_lock_removes_the_rules_of_the_last_one() {
      var overlay = create("Overlay.qml")
      var drop = findChild(overlay, "dropRule"), again = findChild(overlay, "dropAgain")
      var go = findChild(overlay, "leftoversTimer")
      var says = state => overlay.shell = ({ services: ({ "dev.deusvult.vesper": { familyState: Object.assign({}, Model.defaultState(), state) } }) })
      // A block may still be on. Then the rules and marks keep every program away until this shell's own lock does.
      compare([go.running, drop.running, again.running], [false, false, false], "no service yet")
      says({})
      compare(go.running, false, "vesperd didn't answer yet")
      says({ daemonReachable: true, errorMessage: "busy" })
      compare(go.running, false, "nor said whose account this is")
      says({ daemonReachable: true, managed: true, allowed: false })
      compare(go.running, false, "a block is on")
      for (const state of [{ daemonReachable: true }, { daemonReachable: true, isAdmin: true }, { daemonReachable: true, managed: true, allowed: true }]) {
        says(state)
        compare([go.running, go.interval, drop.running, again.running], [true, 1000, false, false], "no block, but not at once")
        go.triggered()
        compare([drop.running, again.running], [true, true], "no block")
        says({ daemonReachable: true, managed: true, allowed: false })
        compare([go.running, drop.running, again.running], [false, false, false], "a block began")
      }
      says({ daemonReachable: true, managed: true, allowed: true })
      go.triggered()
      // Then a program gets the keyboard back without a mouse move. After a lock, the leaving window does that.
      var command = () => drop.command.join(" "), raises = 'alter_zorder({ mode = "top"'
      verify(command().includes('set_prop({ prop = "no_focus", value = "unset"') && command().indexOf(raises) > command().indexOf("no_focus"))

      // Hyprland may be too busy to answer.
      drop.running = false
      drop.exited(124, 0)
      again.triggered()
      compare([drop.running, again.running], [true, true])

      // A lock ends it.
      says({ daemonReachable: true, managed: true, allowed: false })
      overlay.open(JSON.stringify({ mode: "lock", reason: "daily_limit_reached", enforced: true }))
      compare([overlay.held, drop.running, again.running], [true, false, false])
      verify(!command().includes(raises))
      says({ daemonReachable: true, managed: true, allowed: true })
      compare([overlay.held, drop.running, again.running], [false, true, true])
      verify(!command().includes(raises))
      overlay.destroy()
    }

    // The first answer changes several properties of the service, one after the other. None of the steps in between may
    // look like the end of a block.
    function test_a_shell_that_starts_during_a_block_leaves_the_rules_of_the_last_one() {
      var blocked = Object.assign({}, Model.defaultState(), { daemonReachable: true, managed: true, callerIsChild: true, allowed: false, username: "alex" })
      var steps = createTemporaryQmlObject("import QtQuick; QtObject { property bool accountKnown: false; property var familyState }", harness)
      steps.familyState = Model.defaultState()
      for (const [what, svc, answer] of [
        ["one at a time", steps, () => { steps.accountKnown = true; steps.familyState = blocked }],
        ["the real service", create("Service.qml"), svc => { svc.familyState = blocked }],
      ]) {
        var overlay = create("Overlay.qml"), drop = findChild(overlay, "dropRule"), again = findChild(overlay, "dropAgain"), started = 0
        for (const process of [drop, again, findChild(overlay, "leftoversTimer")]) process.runningChanged.connect(() => started += 1)
        overlay.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
        answer(svc)
        compare([overlay.famState.managed, overlay.famState.allowed, started], [true, false, 0], what)
        // Nor may an answer that is taken back at once.
        svc.familyState = Object.assign({}, blocked, { allowed: true })
        svc.familyState = blocked
        wait(1100)
        compare([drop.running, again.running, started], [false, false, 2], what)
        overlay.destroy()
      }
    }

    function test_the_rule_that_keeps_the_lock_in_front_ends_with_the_lock() {
      var overlay = lockedOverlay(["one"]), drop = findChild(overlay, "dropRule"), again = findChild(overlay, "dropAgain")
      var family = allowed => ({ services: ({ "dev.deusvult.vesper": { familyState: Object.assign({}, Model.defaultState(), { managed: true, allowed: allowed }) } }) })
      var asked = function(exitCode) {
        var was = drop.running
        drop.running = false
        if (was) drop.exited(exitCode, 0)
        return was
      }
      var watch = findChild(overlay, "deskWatch").command[2]
      compare([drop.running, again.running], [false, false])
      overlay.shell = family(true)
      verify(/hyprctl eval .*vesper_front:set_enabled\(false\).*vesper_helper:set_enabled\(false\)/.test(drop.command.join(" ")))
      // The watch may still be asking Hyprland then, and must not set the rule again.
      var over = drop.command.join(" ").match(/vesper_over = (\d+)/)
      verify(over && Number(over[1]) > 0 && watch.includes("if vesper_over ~= " + over[1] + " and "))
      // After a reload Hyprland has forgotten the number, and the watch's last answer sets the rule once more.
      verify(asked(0) && again.running && again.interval > 15000)
      again.triggered()
      verify(asked(0) && !again.running)

      // Hyprland doesn't answer: it is asked again until it does, but not forever.
      overlay.shell = family(false)
      overlay.open(JSON.stringify({ mode: "lock", enforced: true }))
      overlay.shell = family(true)
      verify(asked(6))
      again.triggered()
      verify(asked(6) && again.running)
      again.triggered()
      verify(asked(0) && !again.running)
      overlay.shell = family(false)
      overlay.open(JSON.stringify({ mode: "lock", enforced: true }))
      overlay.shell = family(true)
      asked(6)
      for (var i = 0; i < 50 && again.running; i++) { again.triggered(); asked(6) }
      verify(i > 3 && i < 50)

      // The next lock keeps its rule.
      overlay.shell = family(false)
      overlay.open(JSON.stringify({ mode: "lock", enforced: true }))
      overlay.shell = family(true)
      overlay.shell = family(false)
      overlay.open(JSON.stringify({ mode: "lock", enforced: true }))
      compare([drop.running, again.running], [false, false])
      overlay.destroy()
    }

    // Behind the lock, the helper would leave the pointer there, and the lock would never hear that it got it.
    function test_the_rule_puts_the_helper_in_front_of_the_lock() {
      var overlay = lockedOverlay(["one"])
      var rules = findChild(overlay, "deskWatch").command[2].match(/namespace = "[^"]*" }, order = -?\d+/g).map(rule => rule.match(/"(.*)".* (-?\d+)$/))
      var order = function(name) {
        var found = rules.filter(rule => new RegExp("^(" + rule[1] + ")$").test("dev-deusvult-vesper" + name))
        compare(found.length, 1, name)
        return Number(found[0][2])   // the lowest is in front
      }
      verify(order("-helper") < order(""))
      verify(order("-helper") < order("-cover"))
      verify(order("") < 0 && order("-cover") < 0, "in front of windows without a rule")
      overlay.destroy()
    }

    function test_the_helper_closes_and_ends_with_the_lock_when_the_pointer_never_comes() {
      var overlay = lockedOverlay(["one"]), timer = findChild(overlay, "proveTimer")
      overlay.prove()
      draw(overlay, ["one"])
      for (var i = 0; i < 3; i++) {
        compare(overlay.helping, true)
        overlay.pointerEntered()   // while the helper is open, this proves nothing
        if (i < 2) { overlay.helperDrawn("one"); overlay.helperDrawn("one") }
        else { verify(timer.running && timer.interval <= 45000); timer.triggered() }   // it is never drawn
        overlay.keyboardChanged(true)
        compare([overlay.helping, overlay.lockOnScreen], [false, false])
        verify(timer.running && timer.interval <= 30000)
        timer.triggered()
      }
      compare(overlay.helping, true)
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": { familyState: Object.assign({}, Model.defaultState(), { managed: true, allowed: true }) } }) })
      compare([overlay.helping, timer.running, findChild(overlay, "dropRule").running], [false, false, true])
      overlay.destroy()
    }

    function test_the_helper_waits_for_the_lock_and_never_stays() {
      var overlay = lockedOverlay(["one", "two"])
      var timer = findChild(overlay, "proveTimer")
      overlay.deskSeen(desk({ active: false }))
      compare(overlay.helping, false)
      overlay.deskSeen(desk({ monitors: ["one", "two"] }))
      compare(overlay.helping, true)
      overlay.helperDrawn("one"); overlay.helperDrawn("one")
      draw(overlay, ["one"])
      compare(overlay.helping, true, "the lock isn't on the other monitor yet")

      // It closes in any case, and a lock that isn't proven gets another try.
      verify(timer.interval <= 45000)
      timer.triggered()
      compare(overlay.helping, false)
      verify(timer.interval >= 30000, "a slow computer took 15 seconds to hand over the keyboard")
      overlay.keyboardChanged(true)
      compare(overlay.lockOnScreen, false)
      timer.triggered()
      compare(overlay.helping, true)

      // What the lock has drawn still counts then, on a computer slow to draw the rest. The helper, the keyboard
      // and the pointer don't.
      overlay.lockDrawn("two")
      overlay.helperDrawn("one")
      overlay.lockDrawn("two")
      compare(overlay.helping, true, "the helper isn't drawn yet")
      overlay.helperDrawn("one")
      compare([overlay.helping, overlay.lockOnScreen], [false, false])
      overlay.pointerEntered()
      compare(overlay.lockOnScreen, false, "the keyboard came before this try")
      overlay.keyboardChanged(true)
      compare(overlay.lockOnScreen, true)

      // A change on the desktop still starts over.
      overlay.deskSeen(desk({ monitors: ["one", "two"], inputs: ["m", "k", "m2"] }))
      overlay.helperDrawn("one"); overlay.helperDrawn("one")
      compare([overlay.helping, overlay.lockOnScreen], [true, false])
      overlay.destroy()
    }

    function test_only_a_childs_tray_reports_its_version() {
      var svc = create("Service.qml", { manifest: { version: "1.2.3" } })
      var report = findChild(svc, "versionReportProc"), timer = findChild(svc, "versionReportTimer")
      compare([timer.running, report.running], [false, false], "whose computer this is isn't known yet")
      svc.accountChecked = true
      compare(timer.running, false, "a parent's")
      svc.childHere = true
      tryCompare(report, "running", true)
      compare(asked(report), ["--local", "--json", "tray-running", "1.2.3"])
      compare([timer.interval, timer.repeat], [300000, true])

      // An older vesperctl rejecting it changes nothing.
      report.running = false
      report.exited(2, 0)
      timer.triggered()
      compare(report.running, true)
      svc.destroy()
    }

    function test_the_tray_never_reports_the_lock_screen_for_a_parent() {
      var svc = create("Service.qml")
      var overlay = create("Overlay.qml")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": svc }), summon: function(id, json) { overlay.open(json) }, hide: function(id) { overlay.close() } })
      svc.shell = overlay.shell
      var timer = findChild(svc, "lockReportTimer")

      // A parent's own tray: the PIN overlay a parent opens must never report.
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: false, isAdmin: true, callerIsChild: false, allowed: true })
      svc.setLockReport("shown")
      compare(svc.lockReport, "")
      compare(timer.running, false)
      overlay.destroy()
      svc.destroy()
    }

    function test_a_child_is_told_to_save_before_a_limit_closes_an_app() {
      var svc = create("Service.qml"), notifyProc = findChild(svc, "notifyProc")
      var fiveLeft = JSON.stringify({ event: "app_warning", username: "alex", app_key: "steam:413150", app_label: "Stardew Valley", level: "five_min", remaining_secs: 299 })
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: true, callerIsChild: true, username: "alex", allowed: true })
      svc.handleWatchLine(fiveLeft)
      compare(notifyProc.running, true)
      compare(notifyProc.command.slice(-2), ["5 minutes left for Stardew Valley", "Save now. It closes when the time is up."])
      // It goes away by itself, and is seen over a fullscreen game.
      compare(notifyProc.command[notifyProc.command.indexOf("-t") + 1], "6000")
      compare(notifyProc.command[notifyProc.command.indexOf("-a") + 1], "omarchy-action")
      svc.destroy()

      var parent = create("Service.qml")
      parent.familyState = Object.assign({}, parent.familyState, { daemonReachable: true, managed: false, isAdmin: true, callerIsChild: false, allowed: true })
      parent.handleWatchLine(fiveLeft)
      compare(findChild(parent, "notifyProc").running, false)
      parent.destroy()
    }

    function test_the_paused_box_closes_once_its_own_app_is_allowed_again() {
      var svc = create("Service.qml"), overlay = create("Overlay.qml")
      svc.shell = overlay.shell = ({
        services: ({ "dev.deusvult.vesper": svc }),
        summon: function(id, json) { overlay.open(json) },
        hide: function(id) { overlay.close() }
      })
      // The next status: the limits that allow their app right now, and whether the child may use the computer.
      var status = function(openApps, allowed) {
        svc.familyState = Object.assign({}, svc.familyState, {
          daemonReachable: true, managed: true, callerIsChild: true, username: "alex", allowed: allowed,
          activeAppLimits: ["Krita", "Fun time"].map(label => ({ label: label, allowedNow: openApps.indexOf(label) >= 0 })),
          requestableGames: [{ appKey: "steam:1", label: "Game", allowedNow: openApps.indexOf("Game") >= 0 }]
        })
        svc.statusUpdated(svc.familyState)
      }
      status(["Krita", "Fun time", "Game"], true)
      ;[["bin:krita", "Krita"], ["category:fun-time", "Fun time"], ["steam:1", "Game"]].forEach(function(app) {
        svc.handleWatchLine(JSON.stringify({ event: "app_blocked", username: "alex", app_key: app[0], app_label: app[1] }))
        status(["Krita", "Fun time", "Game"], true)
        verify(overlay.opened, "a status from before the limit keeps the box")
        status(["Krita", "Fun time", "Game"].filter(label => label !== app[1]), true)
        verify(overlay.opened, "time for another app keeps the box")
        status([app[1]], true)
        verify(!overlay.opened, app[1])
      })

      // So does the box of a request from the tray.
      status(["Krita"], true)
      svc.summonOverlay({ mode: "request", appKey: "steam:1", appLabel: "Game" })
      status(["Krita"], true)
      verify(overlay.opened)
      status(["Krita", "Game"], true)
      verify(!overlay.opened)

      // A request for time on the computer has nothing to do with an app.
      status([], true)
      svc.summonOverlay({ mode: "request" })
      status([], true)
      status(["Krita", "Fun time", "Game"], true)
      verify(overlay.opened)
      overlay.close()

      // The lock screen stays, whatever is allowed, also when a status from before the lock arrives after it.
      svc.handleWatchLine(JSON.stringify({ event: "app_blocked", username: "alex", app_key: "steam:1", app_label: "Game" }))
      status([], true)
      svc.familyState = Object.assign({}, svc.familyState, { allowed: false, lockReason: "daily_limit_reached" })
      svc.handleWatchLine(JSON.stringify({ event: "lock_overlay", username: "alex", reason: "daily_limit_reached", grace_secs: 0 }))
      status(["Game"], true)
      verify(overlay.opened, "a late status keeps the lock screen")
      status(["Game"], false)
      compare(overlay.mode, "lock")
      verify(overlay.opened)
      overlay.destroy()
      svc.destroy()
    }

    function test_the_lock_screen_cannot_be_replaced_by_one_that_closes() {
      var svc = create("Service.qml")
      var overlay = create("Overlay.qml")
      overlay.shell = ({
        services: ({ "dev.deusvult.vesper": svc }),
        summon: function(id, json) { overlay.open(json) },
        hide: function(id) { overlay.close() }
      })
      svc.shell = overlay.shell
      compare(WlrLayershell.namespace, "dev-deusvult-vesper")
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: true, allowed: false, username: "alex", lockReason: "daily_limit_reached" })
      svc.handleWatchLine(JSON.stringify({ event: "lock_overlay", username: "alex", reason: "daily_limit_reached", grace_secs: 15, message: "Time is up" }))
      compare(overlay.mode, "lock")

      svc.handleWatchLine(JSON.stringify({ event: "app_blocked", username: "alex", app_key: "steam:1", app_label: "Game" }))
      compare(overlay.mode, "lock")
      var ipc = Array.from(svc.resources).find(item => item.target === svc.pluginId)
      ipc.showOverlay()
      compare(overlay.mode, "lock")
      ipc.hideOverlay()
      overlay.dismiss()
      verify(overlay.opened, "the child must not be able to close the lock screen")

      // A later lock still updates it, and once unlocked the next overlay opens as usual, with fresh minutes.
      svc.handleWatchLine(JSON.stringify({ event: "lock_overlay", username: "alex", reason: "manual_lock", grace_secs: 0 }))
      compare(overlay.reason, "manual_lock")
      overlay.selectedMinutes = 60
      svc.familyState = Object.assign({}, svc.familyState, { allowed: true })
      svc.hideOverlay()
      svc.handleWatchLine(JSON.stringify({ event: "app_blocked", username: "alex", app_key: "steam:1", app_label: "Game" }))
      compare(overlay.mode, "app_blocked")
      compare(overlay.selectedMinutes, 30)
      overlay.destroy()
      svc.destroy()
    }

    function test_the_lock_screen_goes_away_only_for_a_child_removed_from_vesper() {
      var svc = create("Service.qml"), overlay = create("Overlay.qml"), statusProc = findChild(svc, "statusProc")
      svc.shell = overlay.shell = ({
        services: ({ "dev.deusvult.vesper": svc }),
        summon: function(id, json) { overlay.open(json); return true },
        hide: function(id) { overlay.close() }
      })
      var blocked = { managed: true, is_admin: false, caller_is_child: true, children: [{ child: { username: "alex" }, access: { allowed: false, lock_reason: "manual_lock" } }] }
      var removed = { managed: false, is_admin: false, caller_is_child: false, children: [] }
      var said = function(text, exitCode) {
        statusProc.stdout.text = text
        statusProc.running = false
        statusProc.stdout.streamFinished()
        statusProc.exited(exitCode, 0)
      }
      var stays = function(why) {
        overlay.dismiss()
        compare([overlay.opened, overlay.held], [true, true], why)
        if (!statusProc.running) svc.refresh()
        compare(statusProc.local, true, why)
      }
      answer(svc, blocked)
      stays("blocked")

      said("", 9); stays("no answer")
      said("", 1); stays("vesperd isn't running")
      said(JSON.stringify({ type: "ok", data: { kind: "status", payload: removed } }).slice(0, -3), 9); stays("half an answer")
      said(JSON.stringify({ type: "error", code: "internal", message: "database is locked" }), 1); stays("vesperd failed")
      said(JSON.stringify({ type: "ok", data: { kind: "pong" } }), 0); stays("an answer to something else")

      // An account with admin rights sees the children who are left, whether they are blocked or not.
      var admin = Object.assign({}, removed, { is_admin: true })
      var others = { managed: true, children: [{ child: { username: "mia" }, access: { allowed: false, lock_reason: "manual_lock" } }] }
      for (var c of [["alone", removed], ["with admin rights", admin], ["with admin rights, another child is blocked", Object.assign({}, admin, others)],
                     ["with admin rights, the Hub moved", Object.assign({}, admin, others, { moved_to: "newhub" })]]) {
        answer(svc, Object.assign({}, blocked, { is_admin: c[1].is_admin }))
        stays(c[0])
        said(JSON.stringify({ type: "error", code: "internal", message: "database is locked" }), 1); stays(c[0] + ", vesperd failed")
        answer(svc, c[1])
        compare([overlay.opened, svc.childHere], [false, false], c[0])
        said("", 1)
        compare([overlay.opened, overlay.held], [false, false], c[0] + ", also when the Hub can't be asked")
        svc.refresh()
      }

      // A parent who was never a child keeps what they have open.
      answer(svc, Object.assign({}, admin, others))
      overlay.open(JSON.stringify({ mode: "pin", targetUser: "mia" }))
      if (!statusProc.running) svc.refresh()
      answerAll(svc, Object.assign({}, admin, others))
      compare([overlay.opened, svc.childHere], [true, false], "a parent")
      overlay.destroy()
      svc.destroy()
    }

    function test_the_lock_screen_shows_why_and_what_to_do() {
      var svc = create("Service.qml")
      var overlay = create("Overlay.qml")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": svc }), hide: function(id) { overlay.close() } })
      var child = Object.assign({}, svc.familyState, { daemonReachable: true, managed: true, callerIsChild: true, allowed: false, username: "alex", lockReason: "daily_limit_reached", phoneCanApprove: true, readsPin: true })
      svc.familyState = child
      var shown = text => itemsWhere(overlay, item => item.visible && item.text === text)[0]
      var field = placeholder => itemsWhere(overlay, item => item.visible && item.placeholderText === placeholder)[0]
      var lock = extra => overlay.open(JSON.stringify(Object.assign({ mode: "lock", reason: "daily_limit_reached", message: "Time is up", enforced: true }, extra)))

      for (const [reason, title] of [["daily_limit_reached", "lock.dailyLimit"], ["outside_allowed_hours", "lock.downtime"], ["manual_lock", "lock.manual"], ["disabled", "lock.disabled"]]) {
        lock({ reason: reason })
        verify(shown(title), reason)
        verify(shown("Time is up"))
      }
      compare(shown("action.close"), undefined, "a lock screen has no way out")

      // The countdown says whether the child is locked out or logged out, and ends with the message alone.
      lock({ graceSecs: 2 })
      verify(shown("Time is up — lock.grace"))
      lock({ graceSecs: 2, logsOut: true })
      verify(shown("Time is up — lock.graceLogout"))
      var countdown = Array.from(overlay.resources).find(item => item.interval === 1000 && item.repeat)
      verify(countdown.running)
      countdown.triggered()
      compare(overlay.graceRemaining, 1)
      countdown.triggered()
      countdown.triggered()
      compare(overlay.graceRemaining, 0)
      verify(shown("Time is up"))
      verify(!countdown.running)
      lock({ graceSecs: 2, message: "" })
      verify(shown("lock.grace"))
      svc.familyState = Object.assign({}, child, { allowed: true })
      overlay.close()
      verify(!countdown.running)
      svc.familyState = child

      // Asking for time, until the parent's Hub refuses.
      lock()
      verify(shown("+30m").selected && !shown("+1h").selected)
      shown("+1h").clicked()
      field("request.notePlaceholder").text = "Homework"
      var canAsk = () => [shown("+15m"), field("request.notePlaceholder"), shown("request.send")].map(item => item.enabled)
      compare(canAsk(), [true, true, true])
      shown("request.send").clicked()
      var actionProc = Array.from(svc.resources).find(item => item.objectName === "actionProc")
      verify(actionProc.command.includes("60") && actionProc.command.includes("--note=Homework"))
      compare(shown("request.sent").color, Color.accent)
      compare(canAsk(), [false, false, false])
      svc.actionBusy = false
      compare(canAsk(), [false, false, false], "still waiting for a parent")
      svc.requestSent(false, "Not today")
      compare(shown("Not today").color, Color.urgent)
      compare(canAsk(), [true, true, true])

      // A request that already waits says so instead of asking again.
      svc.familyState = Object.assign({}, child, { pendingRequests: 1, requestAllowed: false, requestBlockReason: "pending_request" })
      verify(shown("request.pendingNotice"))
      compare(canAsk(), [false, false, false])
      actionProc.command = []
      overlay.submitRequest()
      compare(actionProc.command, [])

      // A phone's approval comes first. A parent can still unlock here, with their PIN and their choice of minutes.
      verify(shown("request.phoneHint"))
      shown("pin.openInstead").clicked()
      compare(shown("request.send"), undefined)
      compare(shown("+15m").enabled, true)
      overlay.pinHasLetters = true
      field("pin.placeholder").text = "12"
      shown("pin.submit").clicked()
      compare(shown("pin.invalid").color, Color.urgent)
      overlay.pinHasLetters = true
      field("pin.placeholder").text = "1234"
      shown("pin.submit").clicked()
      compare(Array.from(svc.resources).find(item => item.objectName === "pinProc").running, true)
      compare(svc.actionBusy, true)
      svc.pinUnlockFinished(false, "Incorrect parent PIN")
      compare(shown("Incorrect parent PIN").color, Color.urgent)
      svc.pinUnlockFinished(true, "Session unlocked")
      compare(overlay.opened, false)

      // When no phone can answer, the PIN comes first and no phone is promised.
      svc.familyState = Object.assign({}, child, { phoneCanApprove: false })
      lock()
      verify(shown("pin.starting"))
      shown("request.section").clicked()
      verify(shown("request.send") && shown("pin.open"))
      compare(shown("request.phoneHint"), undefined)
      svc.familyState = child

      // Without the service nothing can be sent, and it says so.
      lock()
      overlay.shell = null
      overlay.submitRequest()
      compare(shown("status.offline").color, Color.urgent)
      overlay.destroy()
      svc.destroy()
    }

    function test_vesperd_reads_the_pin_on_a_childs_desktop() {
      var svc = create("Service.qml")
      var overlay = create("Overlay.qml")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": svc }), hide: function(id) { overlay.close() } })
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: true, callerIsChild: true, allowed: false, username: "alex", phoneCanApprove: true, readsPin: true })
      var shown = text => itemsWhere(overlay, item => item.visible && item.text === text)[0]
      var box = () => itemsWhere(overlay, item => item.visible && item.password === true)[0]
      var proc = Array.from(svc.resources).find(item => item.objectName === "pinBoxProc")
      var retry = Array.from(overlay.resources).find(item => item.objectName === "pinRetry")
      var says = answer => proc.stdout.read(JSON.stringify(answer))
      var entry = (state, digits) => says({ type: "ok", data: { kind: "pin_entry", payload: { state: state, digits: digits || 0 } } })
      var ends = state => { entry(state); proc.running = false; proc.exited(0, 0) }
      var open = () => { overlay.enforced = false; overlay.close(); overlay.open(JSON.stringify({ mode: "lock", reason: "daily_limit_reached", enforced: true, appKey: "" })); shown("pin.openInstead").clicked() }

      overlay.open(JSON.stringify({ mode: "lock", reason: "daily_limit_reached", enforced: true }))
      verify(!proc.running, "not before the PIN form is open")
      shown("pin.openInstead").clicked()
      verify(proc.running && proc.command.includes("--local") && proc.command.includes("enter") && proc.command.includes("30"))
      compare(box(), undefined, "no box to type in before vesperd reads")
      verify(shown("pin.starting"))
      entry("reading", 0)
      compare([box().readOnly, shown("pin.starting")], [true, undefined])
      entry("reading", 3)
      compare(box().text.length, 3)
      says({ type: "error", code: "invalid_pin", message: "Incorrect parent PIN." })
      entry("reading", 0)
      verify(shown("Incorrect parent PIN."))
      compare([box().text, proc.running], ["", true])

      // It stops when the form closes, and without a PIN to check it waits for a click.
      shown("request.section").clicked()
      verify(!proc.running)
      open()
      says({ type: "error", code: "pin_not_configured", message: "Parent PIN has not been configured yet." })
      proc.running = false
      proc.exited(0, 0)
      compare([box(), shown("pin.submit"), proc.running, retry.running], [undefined, undefined, false, false])
      shown("pin.again").clicked()
      verify(proc.running)
      ends("escape")
      verify(shown("request.send"), "Escape goes back to asking")

      // A letter opens the box that reads the keys itself, until the form opens again.
      open()
      entry("reading", 2)
      ends("letter")
      compare([box().readOnly, box().text, proc.running], [false, "", false])
      verify(shown("pin.fromTheStart"))
      open()
      compare([box(), proc.running], [undefined, true])

      // Without the keyboard it says what a parent can do instead, and keeps trying.
      ends("unavailable")
      compare([box(), retry.running], [undefined, true])
      verify(shown("pin.starting"))
      retry.triggered()
      verify(proc.running)
      proc.running = false
      proc.exited(1, 0)
      compare([box(), shown("pin.submit")], [undefined, undefined])
      verify(shown("pin.usePhone"))
      svc.familyState = Object.assign({}, svc.familyState, { phoneCanApprove: false })
      verify(shown("pin.offline"))
      retry.triggered()
      entry("reading", 0)
      compare([box().readOnly, retry.running], [true, false])

      // After too many wrong PINs the box stays, and without a PIN to check it waits for a click.
      says({ type: "error", code: "rate_limited", message: "Too many failed PIN attempts. Try again in 60s." })
      verify(proc.running && box() && shown("Too many failed PIN attempts. Try again in 60s."))
      says({ type: "error", code: "pin_not_configured", message: "Parent PIN has not been configured yet." })
      compare([proc.running, retry.running], [false, false])
      verify(shown("pin.again") && shown("Parent PIN has not been configured yet."))
      shown("pin.again").clicked()
      says({ type: "ok", data: { kind: "pin_unlocked", payload: { grant: {} } } })
      compare(overlay.opened, false)
      verify(!proc.running)

      // The box takes the PIN itself while an older vesperd runs, as during an update.
      svc.familyState = Object.assign({}, svc.familyState, { readsPin: false, phoneCanApprove: true })
      open()
      compare([box().readOnly, proc.running], [false, false])
      box().text = "482915"
      shown("pin.submit").clicked()
      var typed = Array.from(svc.resources).find(item => item.objectName === "pinProc")
      verify(typed.running && typed.command.includes("unlock"))

      // A parent's own desktop reads it as before.
      svc.familyState = Object.assign({}, svc.familyState, { callerIsChild: false, isAdmin: true })
      overlay.open(JSON.stringify({ mode: "pin", targetUser: "alex" }))
      compare([box().readOnly, proc.running], [false, false])
      overlay.destroy()
      svc.destroy()
    }

    // A letter opens an ordinary box, for one PIN only.
    function test_the_box_for_letters_doesnt_stay_data() {
      return [{ tag: "form closed" }, { tag: "a PIN was tried" }, { tag: "too short to try" }, { tag: "a minute is over" }]
    }
    function test_the_box_for_letters_doesnt_stay(data) {
      var svc = create("Service.qml")
      var overlay = create("Overlay.qml")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: true, callerIsChild: true, allowed: false, username: "alex", phoneCanApprove: true, readsPin: true })
      var shown = text => itemsWhere(overlay, item => item.visible && item.text === text)[0]
      var box = itemsWhere(overlay, item => item.password === true)[0]
      var proc = Array.from(svc.resources).find(item => item.objectName === "pinBoxProc")
      var idle = findChild(overlay, "letterTimer")
      overlay.open(JSON.stringify({ mode: "lock", reason: "daily_limit_reached", enforced: true }))
      shown("pin.openInstead").clicked()
      compare(idle.running, false)
      proc.stdout.read(JSON.stringify({ type: "ok", data: { kind: "pin_entry", payload: { state: "letter", digits: 0 } } }))
      proc.running = false
      proc.exited(0, 0)
      compare([box.visible, box.readOnly, proc.running, idle.running, idle.interval], [true, false, false, true, 60000])

      if (data.tag === "form closed") {
        shown("request.section").clicked()
        shown("pin.openInstead").clicked()
      } else if (data.tag === "a minute is over") {
        // Typing doesn't make it longer.
        idle.interval = 400
        box.text = "a"
        compare(overlay.pinHasLetters, true)
        for (var i = 0; i < 4; i++) { wait(150); if (!box.readOnly) box.text += "a" }
        compare(overlay.pinHasLetters, false)
        compare(shown("pin.fromTheStart"), undefined)
      } else {
        box.text = data.tag === "a PIN was tried" ? "secret" : "ab"
        shown("pin.submit").clicked()
        compare(Array.from(svc.resources).find(item => item.objectName === "pinProc").running, data.tag === "a PIN was tried")
      }
      compare([box.visible, box.readOnly, box.text, proc.running, idle.running], [false, true, "", true, false])
      overlay.destroy()
      svc.destroy()
    }

    // A keyboard layout can move the digits, and vesperd doesn't know. A parent who knows the PIN then needs another way.
    function test_two_wrong_pins_point_to_the_phone() {
      var svc = create("Service.qml")
      var overlay = create("Overlay.qml")
      overlay.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: true, callerIsChild: true, allowed: false, username: "alex", phoneCanApprove: true, readsPin: true })
      var shown = text => itemsWhere(overlay, item => item.visible && item.text === text).length
      var box = itemsWhere(overlay, item => item.password === true)[0]
      var proc = Array.from(svc.resources).find(item => item.objectName === "pinBoxProc")
      var says = answer => proc.stdout.read(JSON.stringify(answer))
      var wrong = () => {
        says({ type: "error", code: "invalid_pin", message: "Incorrect parent PIN." })
        says({ type: "ok", data: { kind: "pin_entry", payload: { state: "reading", digits: 0 } } })
      }
      overlay.open(JSON.stringify({ mode: "lock", reason: "daily_limit_reached", enforced: true }))
      itemsWhere(overlay, item => item.visible && item.text === "pin.openInstead")[0].clicked()
      wrong()
      compare([shown("request.phoneHint"), shown("Incorrect parent PIN.")], [0, 1])
      wrong()
      compare([shown("request.phoneHint"), shown("pin.usePhone"), box.visible, proc.running], [1, 0, true, true], "the box stays")
      svc.familyState = Object.assign({}, svc.familyState, { phoneCanApprove: false })
      compare([shown("request.phoneHint"), shown("pin.getOnline")], [0, 1])

      // The hint for a box that is gone says the same, so there is only one of them.
      overlay.pinRefusals = 2
      proc.running = false
      proc.exited(1, 0)
      compare([shown("pin.getOnline"), shown("pin.offline")], [0, 1])

      // The next lock starts afresh.
      overlay.enforced = false
      overlay.close()
      overlay.open(JSON.stringify({ mode: "lock", reason: "daily_limit_reached", enforced: true }))
      compare([shown("pin.getOnline"), overlay.pinFailures], [0, 0])
      overlay.destroy()
      svc.destroy()
    }

    function test_ipc_opens_one_panel_on_the_focused_monitor() {
      var svc = create("Service.qml")
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, isAdmin: true })
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      var left = create("Panel.qml", { bar: fakeBar, screenName: "DP-1" })
      var right = create("Panel.qml", { bar: fakeBar, screenName: "DP-2" })
      fakeBar.moduleWidgets = function(id) { return id === "dev.deusvult.vesper" ? [left, right] : [] }
      var opened = function() { return [left.opened, right.opened] }

      Hyprland.focusedMonitor = { name: "DP-2" }
      svc.panelCommand("toggle")
      compare(opened(), [false, true])
      svc.panelCommand("open")
      compare(opened(), [false, true])
      Hyprland.focusedMonitor = { name: "DP-1" }
      svc.panelCommand("toggle")
      compare(opened(), [false, false], "toggle must close the open popout, not move it")
      svc.panelCommand("open")
      compare(opened(), [true, false])
      svc.panelCommand("close")
      compare(opened(), [false, false])

      Hyprland.focusedMonitor = null
      fakeBar.moduleWidgets = function(id) { return [] }
      left.destroy()
      right.destroy()
      svc.destroy()
      fakeBar.shell = null
    }

    function test_panel_tells_a_parent_about_one_uncapped_or_disabled_child() {
      var svc = create("Service.qml")
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      var panel = create("Panel.qml", { bar: fakeBar })
      var show = function(access) {
        svc.familyState = Model.parseStatusResponse(JSON.stringify({ type: "ok", data: { kind: "status", payload: {
          managed: true, is_admin: true, children: [{ child: { username: "alex", display_name: "Alex" }, access: access }]
        } } }))
        panel.localFeedback = "All kids paused"
        return itemsWhere(panel, item => item.visible && item.text === "All kids paused").length
      }
      compare(show({ allowed: true, daily_limit_secs: null }), 1, "no cap")
      compare(show({ allowed: true, daily_limit_secs: 3600, remaining_secs: 600 }), 1, "a cap")
      compare(show({ allowed: false, lock_reason: "disabled" }), 1)
      compare(panel.kidSummaryStatus(svc.familyState.children[0]), "parent.statusDisabled")

      // The disabled child's own tray.
      svc.familyState = Object.assign({}, svc.familyState, { isAdmin: false, callerIsChild: true })
      verify(itemsWhere(panel, item => item.visible && item.text === "lock.disabled").length > 0)
      compare(itemsWhere(panel, item => item.slotSize !== undefined)[0].tooltipText, "lock.disabled")
      panel.destroy()
      svc.destroy()
      fakeBar.shell = null
    }

    function test_panel_follows_the_theme_and_the_shells_label_width() {
      var svc = create("Service.qml")
      svc.familyState = Object.assign({}, svc.familyState, { daemonReachable: true, managed: true, username: "alex", dailyLimitSecs: 7200, remainingSecs: 3600 })
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      var panel = create("Panel.qml", { bar: fakeBar })
      var button = itemsWhere(panel, item => item.slotSize !== undefined)[0]
      compare(button.labelText, "1h 00m")
      compare(button.implicitWidth, Style.bar.iconSlot + 40, "the label's width must be added once")
      button.labelExtent = undefined // As in Omarchy 4.6.0-rc1 and older.
      compare(button.slotSize, Style.bar.iconSlot * 2.8)

      var overlay = create("Overlay.qml")
      // Every card tints its border. Other rectangles only have Qt's default one, which isn't drawn.
      var borders = () => itemsWhere(panel, item => item.border !== undefined && item.border.color.a < 1)
        .concat(itemsWhere(overlay, item => item.border !== undefined && item.border.color.a < 1)).map(item => item.border.width)
      verify(borders().length >= 7 && borders().every(width => width === 1))
      Style.normalBorderWidth = 0
      verify(borders().every(width => width === 0), "the theme asks for no borders")
      Style.normalBorderWidth = 1
      overlay.destroy()
      panel.destroy()
      svc.destroy()
      fakeBar.shell = null
    }

    function test_parent_computer_shares_its_model_when_a_child_is_turned_on() {
      var svc = create("Service.qml", { manifest: ({ id: "dev.deusvult.vesper", version: "0.18.2" }) })
      var hostProc = findChild(svc, "aiHostProc")
      var receive = (payload) => { svc.refresh(); answerAll(svc, Object.assign({ daemon_version: "0.18.2", managed: true, children: [] }, payload)) }
      var finish = (outcome) => {
        hostProc.stdout.text = JSON.stringify({ type: "ok", outcome: outcome })
        hostProc.running = false
        hostProc.exited(0, 0)
      }

      receive({ is_admin: true, local_ai_wanted: false })
      verify(!hostProc.running, "no child has Local AI on")
      receive({ is_admin: true, caller_is_child: true, local_ai_wanted: true })
      verify(!hostProc.running, "a child's own tray never shares")
      receive({ is_admin: true, local_ai_wanted: true })
      verify(hostProc.running)
      compare(asked(hostProc), ["--json", "ai", "host"])

      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      var panel = create("Panel.qml", { bar: fakeBar })
      finish({ hosting: true, problem: "dad-spark needs an administrator password once.", needs_operator: true })
      var allow = findChild(panel, "allowSharingBtn")
      verify(allow.visible)
      panel.open()
      allow.clicked()
      compare(asked(hostProc), ["--json", "ai", "host", "--allow-sharing"])
      verify(!panel.opened, "the popout must give the keyboard back for the password")
      verify(!allow.enabled, "a second click would be lost while the first one runs")
      finish({ hosting: true, problem: null, needs_operator: false })
      verify(!allow.visible)
      receive({ is_admin: true, local_ai_wanted: true })
      verify(!hostProc.running, "an unchanged status does not share again")
      panel.destroy()
      svc.destroy()
      fakeBar.shell = null
    }

    function test_service_remote_hub_ctl_args_and_console_launch() {
      var svc = create("Service.qml", {
        manifest: ({ id: "dev.deusvult.vesper", version: "0.14.1" })
      })

      // Once this computer's vesperd did not claim the account, vesperctl follows the parent's Hub sign-in.
      answer(svc, null)

      // openDashboard delegates to vesper-console (which honors remote Hub login).
      var openProc = findChild(svc, "openProc")
      verify(openProc !== null, "openProc should be discoverable")
      svc.setupState = ({ serveUrl: "https://hub.example.ts.net:8443" })
      verify(svc.openDashboard("requests"))
      compare(openProc.command, ["env", "vesper-console", "requests"])

      // Auto-republish on a signed-in remote parent desktop omits --socket and guards against clobbering another host.
      var aiPublishProc = findChild(svc, "aiPublishProc")
      verify(aiPublishProc !== null, "aiPublishProc should be discoverable")
      svc.publishLocalAiHost()
      compare(asked(aiPublishProc), ["ai", "publish", "--quiet", "--if-published-host"])

      // The popout is closed by the time a model launch fails, so the reason must reach a notification.
      var aiLaunchProc = findChild(svc, "aiLaunchProc")
      var notifyProc = findChild(svc, "notifyProc")
      verify(aiLaunchProc !== null && notifyProc !== null)
      notifyProc.running = false
      verify(svc.launchLocalAi("dad-spark", "qwen3.8-27b-gufo", "pi"))
      compare(asked(aiLaunchProc), ["--json", "ai", "launch", "dad-spark/qwen3.8-27b-gufo", "--harness", "pi"])
      aiLaunchProc.stderr.text = "vesperctl: pi is not installed\n"
      aiLaunchProc.running = false
      aiLaunchProc.exited(1, 0)
      verify(notifyProc.running)
      compare(notifyProc.command[notifyProc.command.length - 1], "pi is not installed")

      svc.destroy()
    }

    function test_panel_truthful_parent_tray_states_for_remote_hub_and_local_pc() {
      var svc = create("Service.qml", {
        manifest: { id: "dev.deusvult.vesper", version: "0.16.0" }
      })
      answer(svc, null)
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })

      var panel = create("Panel.qml", { bar: fakeBar })

      var updateCard = findChild(panel, "updateCard")
      var updateTitle = findChild(panel, "updateCardTitle")
      var updateSummary = findChild(panel, "updateCardSummary")
      var updateDetail = findChild(panel, "updateCardDetail")
      var updateNowBtn = findChild(panel, "updateNowBtn")
      var updateDetailsBtn = findChild(panel, "updateDetailsBtn")
      verify(updateCard !== null && updateTitle !== null && updateNowBtn !== null && updateDetailsBtn !== null)

      // 1. Remote NixOS Hub behind (0.15.2), this parent PC up to date (0.16.0)
      svc.familyState = Object.assign({}, svc.familyState, {
        daemonReachable: true,
        daemonVersion: "0.15.2",
        clientVersion: "0.16.0",
        remoteHub: true,
        isAdmin: true,
        callerIsChild: false,
        managed: false,
        pendingRequests: 0,
        releaseCurrentVersion: "0.15.2",
        releaseLatestVersion: "0.16.0",
        releaseUpdateAvailable: true,
        releaseSource: "pkg.deusvult.dev",
        releaseHubDeviceName: "Home Hub",
        releaseFleetChecked: true,
        releaseOutdatedDevices: [
          {
            deviceId: "hub-nix",
            deviceName: "Home Hub",
            currentVersion: "0.15.2",
            isHub: true,
            online: true,
            platform: "linux",
            pkgManager: "nixos",
            declarative: true,
            canRemoteUpdate: false,
            updating: false
          }
        ]
      })
      wait(10)
      compare(panel.hasUpstreamUpdate, true)
      compare(panel.hasActionableUpdate, false)
      compare(panel.barLabel, "")
      compare(updateCard.visible, true)
      compare(updateNowBtn.visible, false)
      compare(updateDetailsBtn.visible, true)
      compare(updateTitle.text, "Home Hub behind · v0.16.0")
      verify(updateSummary.text.indexOf("NixOS") !== -1)
      compare(updateDetail.text, "This PC is up to date (v0.16.0).")
      compare(panel.footerVersionLabel, "app.title v0.16.0 · Hub v0.15.2")

      // 2. Remote NixOS Hub + updatable Kid Laptop behind -> Update Now appears and bar shows arrow
      svc.familyState = Object.assign({}, svc.familyState, {
        releaseOutdatedDevices: [
          {
            deviceId: "hub-nix",
            deviceName: "Home Hub",
            currentVersion: "0.15.2",
            isHub: true,
            online: true,
            platform: "linux",
            pkgManager: "nixos",
            declarative: true,
            canRemoteUpdate: false,
            updating: false
          },
          {
            deviceId: "kid-1",
            deviceName: "Kid Laptop",
            currentVersion: "0.15.2",
            isHub: false,
            online: true,
            platform: "linux",
            pkgManager: "pacman",
            declarative: false,
            canRemoteUpdate: true,
            updating: false
          }
        ]
      })
      wait(10)
      compare(panel.hasActionableUpdate, true)
      compare(panel.barLabel, "\u2191")
      compare(updateNowBtn.visible, true)
      compare(updateTitle.text, "Vesper v0.16.0 · 2 machines behind")

      // 3. Remote parent PC itself behind (0.15.2), Hub already on 0.16.0 -> Update Now updates this PC, not the Hub's fleet
      svc.manifest = ({ id: "dev.deusvult.vesper", version: "0.15.2" })
      svc.familyState = Object.assign({}, svc.familyState, {
        daemonVersion: "0.16.0",
        clientVersion: "0.15.2",
        remoteHub: true,
        releaseCurrentVersion: "0.16.0",
        releaseLatestVersion: "0.16.0",
        releaseUpdateAvailable: false,
        releaseFleetChecked: true,
        releaseOutdatedDevices: []
      })
      wait(10)
      compare(svc.shellReloadRecommended, false)
      compare(svc.pluginFilesOutdated, false)
      compare(panel.hasUpstreamUpdate, true)
      compare(panel.hasActionableUpdate, true)
      compare(panel.barLabel, "\u2191")
      compare(updateNowBtn.visible, true)
      compare(updateTitle.text, "This PC behind · v0.16.0")
      compare(panel.footerVersionLabel, "app.title v0.15.2 · Hub v0.16.0")

      var actionProc = findChild(svc, "actionProc")
      var selfUpdateProc = findChild(svc, "selfUpdateProc")
      verify(actionProc !== null && selfUpdateProc !== null)
      updateNowBtn.clicked()
      compare(selfUpdateProc.command, ["env", "vesper-self-update"])
      verify(selfUpdateProc.running)
      verify(!actionProc.running, "must not ask the Hub when only this PC is behind")
      compare(updateNowBtn.enabled, false)
      verify(!panel.opened, "the popout must give the keyboard back for the password")

      // A failed update says why in the popout, keeps the shell running, and can be tried again.
      panel.open()
      selfUpdateProc.stderr.text = "error: details\nVesper 0.16.0-1 needs newer system libraries."
      selfUpdateProc.running = false
      selfUpdateProc.exited(1, 0)
      compare(panel.localFeedback, "Vesper 0.16.0-1 needs newer system libraries.")
      compare(updateNowBtn.enabled, true)
      verify(panel.opened)

      compare(svc.shellRestarting, false)

      // Nothing to install yet: no shell restart.
      updateNowBtn.clicked()
      selfUpdateProc.stdout.text = "Vesper is already up to date (0.15.2-1)."
      selfUpdateProc.running = false
      selfUpdateProc.exited(0, 0)
      compare(svc.shellRestarting, false)

      // An installed update restarts the shell to load the new tray.
      updateNowBtn.clicked()
      selfUpdateProc.stdout.text = "Vesper updated from 0.15.2-1 to 0.16.0-1."
      selfUpdateProc.running = false
      selfUpdateProc.exited(0, 0)
      compare(svc.shellRestarting, true)

      // 4. This PC and a Kid Laptop behind -> one click updates both
      svc.familyState = Object.assign({}, svc.familyState, {
        releaseOutdatedDevices: [
          { deviceId: "kid-1", deviceName: "Kid Laptop", currentVersion: "0.15.2", isHub: false, online: true, platform: "linux", pkgManager: "pacman", declarative: false, canRemoteUpdate: true, updating: false }
        ]
      })
      wait(10)
      compare(updateNowBtn.text, "Update 2 PCs")
      updateNowBtn.clicked()
      verify(selfUpdateProc.running)
      verify(actionProc.running)
      compare(asked(actionProc), ["--json", "maint", "update-all"])

      panel.destroy()
      svc.destroy()
      fakeBar.shell = null
    }
  }
}
