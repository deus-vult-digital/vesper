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

      // 4. Child view never surfaces upstream updates
      svc.familyState = Object.assign({}, svc.familyState, {
        daemonVersion: "0.14.0",
        isAdmin: false,
        callerIsChild: true,
        managed: true,
        allowed: true,
        dailyLimitSecs: 3600,
        remainingSecs: 1800,
        releaseLatestVersion: "0.15.0",
        releaseUpdateAvailable: true
      })
      wait(10)
      compare(svc.upstreamUpdateAvailable, false)
      compare(panel.hasUpstreamUpdate, false)

      panel.destroy()
      svc.destroy()
      fakeBar.shell = null
    }
  }
}
