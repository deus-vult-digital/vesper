import QtQuick
import QtTest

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
  }

  TestCase {
    name: "VesperQmlComponents"
    when: windowShown

    function test_service_and_panel_instantiate_with_cursor_surface_rows() {
      var svcComp = Qt.createComponent("../Service.qml")
      compare(svcComp.status, Component.Ready, "Service.qml failed to load: " + svcComp.errorString())
      var svc = svcComp.createObject(harness)
      verify(svc !== null, "Service.qml instance should be created")

      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })

      var panelComp = Qt.createComponent("../Panel.qml")
      compare(panelComp.status, Component.Ready, "Panel.qml failed to load: " + panelComp.errorString())
      var panel = panelComp.createObject(harness, {
        bar: fakeBar
      })
      verify(panel !== null, "Panel.qml instance should be created")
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
          }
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
      var svcComp = Qt.createComponent("../Service.qml")
      compare(svcComp.status, Component.Ready, "Service.qml failed to load: " + svcComp.errorString())
      var svc = svcComp.createObject(harness)
      verify(svc !== null)

      var fakeShell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      fakeBar.shell = fakeShell

      var panelComp = Qt.createComponent("../Panel.qml")
      compare(panelComp.status, Component.Ready, "Panel.qml failed to load: " + panelComp.errorString())
      var panel = panelComp.createObject(harness, { bar: fakeBar })
      verify(panel !== null)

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
      var svcComp = Qt.createComponent("../Service.qml")
      compare(svcComp.status, Component.Ready, "Service.qml failed to load: " + svcComp.errorString())
      var svc = svcComp.createObject(harness, {
        manifest: { id: "dev.deusvult.vesper", version: "0.14.0" }
      })
      verify(svc !== null)
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })

      var panelComp = Qt.createComponent("../Panel.qml")
      compare(panelComp.status, Component.Ready, "Panel.qml failed to load: " + panelComp.errorString())
      var panel = panelComp.createObject(harness, { bar: fakeBar })
      verify(panel !== null)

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
      var svcComp = Qt.createComponent("../Service.qml")
      compare(svcComp.status, Component.Ready, "Service.qml failed to load: " + svcComp.errorString())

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

      var svc = svcComp.createObject(harness, {
        shell: fakeShell,
        manifest: ({ id: "dev.deusvult.vesper", version: "0.14.0" })
      })
      verify(svc !== null)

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
        JSON.stringify({ event: "app_warning", child_uid: 1001, username: "alex", app_key: "steam:413150", app_label: "Stardew Valley", level: "five_min", remaining_secs: 300, message: "5 minute(s) left for Stardew Valley." }),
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

      svc.destroy()
    }

    function test_a_slow_hub_does_not_invite_granting_time_twice() {
      var svc = Qt.createComponent("../Service.qml").createObject(harness)
      verify(svc.submitAdminGrant("alex", 30, "screen-time"))
      wait(3300) // A remote Hub may take up to 15s to answer.
      compare(svc.actionBusy, true, "the grant must stay pending, or the parent grants it again")
      compare(svc.actionStatus, "")
      svc.destroy()
    }

    function test_failed_status_polls_do_not_change_whose_computer_this_is() {
      var shown = []
      var hidden = 0
      var svc = Qt.createComponent("../Service.qml").createObject(harness, {
        shell: ({ summon: function(id, json) { shown.push(JSON.parse(json).mode) }, hide: function(id) { hidden += 1 } })
      })
      var statusProc = findChild(svc, "statusProc")
      verify(statusProc !== null)
      var poll = function(payload) {
        statusProc.stdout.text = payload ? JSON.stringify({ type: "ok", data: { kind: "status", payload: payload } }) : ""
        statusProc.stdout.streamFinished()
        statusProc.running = false
        statusProc.exited(payload ? 0 : 9, 0)
      }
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
      statusProc = findChild(svc, "statusProc")
      svc.handleWatchLine(lockAlex)
      poll(alex(false))
      compare(shown, ["lock"])
      poll(null)
      poll(alex(true))
      compare(hidden, 1, "the lock screen must clear after a failed poll")
      svc.destroy()
    }

    function test_service_remote_hub_ctl_args_and_console_launch() {
      var svcComp = Qt.createComponent("../Service.qml")
      compare(svcComp.status, Component.Ready, "Service.qml failed to load: " + svcComp.errorString())

      var svc = svcComp.createObject(harness, {
        manifest: ({ id: "dev.deusvult.vesper", version: "0.14.1" })
      })
      verify(svc !== null)

      // Default socketPath omits --socket so vesperctl honors remote parent client.json.
      compare(svc.ctlArgs(["status"]), ["vesperctl", "--json", "status"])
      compare(svc.ctlArgs(["watch"], false), ["vesperctl", "watch"])

      // Custom socketPath explicitly passes --socket.
      var customSvc = svcComp.createObject(harness, {
        manifest: ({ id: "dev.deusvult.vesper", version: "0.14.1" }),
        settings: ({ socketPath: "/tmp/custom-vesper.sock" })
      })
      verify(customSvc !== null)
      compare(customSvc.ctlArgs(["status"]), ["vesperctl", "--socket", "/tmp/custom-vesper.sock", "--json", "status"])
      customSvc.destroy()

      // openDashboard delegates to vesper-console (which honors remote Hub login).
      var openProc = findChild(svc, "openProc")
      verify(openProc !== null, "openProc should be discoverable")
      svc.setupState = ({ serveUrl: "https://hub.example.ts.net:8443" })
      verify(svc.openDashboard("requests"))
      compare(openProc.command, ["vesper-console", "requests"])

      // Auto-republish on a signed-in remote parent desktop omits --socket and guards against clobbering another host.
      var aiPublishProc = findChild(svc, "aiPublishProc")
      verify(aiPublishProc !== null, "aiPublishProc should be discoverable")
      svc.publishLocalAiHost()
      compare(aiPublishProc.command, ["vesperctl", "ai", "publish", "--quiet", "--if-published-host"])

      // The popout is closed by the time a model launch fails, so the reason must reach a notification.
      var aiLaunchProc = findChild(svc, "aiLaunchProc")
      var notifyProc = findChild(svc, "notifyProc")
      verify(aiLaunchProc !== null && notifyProc !== null)
      notifyProc.running = false
      verify(svc.launchLocalAi("dad-spark", "qwen3.8-27b-gufo", "pi"))
      compare(aiLaunchProc.command, ["vesperctl", "--json", "ai", "launch", "dad-spark/qwen3.8-27b-gufo", "--harness", "pi"])
      aiLaunchProc.stderr.text = "vesperctl: pi is not installed\n"
      aiLaunchProc.running = false
      aiLaunchProc.exited(1, 0)
      verify(notifyProc.running)
      compare(notifyProc.command[notifyProc.command.length - 1], "pi is not installed")

      svc.destroy()
    }

    function test_panel_truthful_parent_tray_states_for_remote_hub_and_local_pc() {
      var svcComp = Qt.createComponent("../Service.qml")
      compare(svcComp.status, Component.Ready, "Service.qml failed to load: " + svcComp.errorString())
      var svc = svcComp.createObject(harness, {
        manifest: { id: "dev.deusvult.vesper", version: "0.16.0" }
      })
      verify(svc !== null)
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })

      var panelComp = Qt.createComponent("../Panel.qml")
      compare(panelComp.status, Component.Ready, "Panel.qml failed to load: " + panelComp.errorString())
      var panel = panelComp.createObject(harness, { bar: fakeBar })
      verify(panel !== null)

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
      compare(actionProc.command, ["vesperctl", "--json", "maint", "update-all"])

      panel.destroy()
      svc.destroy()
      fakeBar.shell = null
    }
  }
}
