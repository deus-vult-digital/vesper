import QtQuick
import QtTest
import qs.Commons
import "../../lib/Model.js" as Model

// Draws the tray and the lock screen in every theme and measures each text against what is behind it.
// tests/themes/run.sh starts it with Omarchy's own colors and widgets.
Item {
  id: harness
  width: 760
  height: 1100

  property bool lock: false
  readonly property string dir: "/tmp/vesper-themes"

  Rectangle { anchors.fill: parent; color: harness.lock ? Color.background : Color.popups.background }
  Item { id: stage; x: 20; y: 20; width: harness.width - 40; height: 640 }

  QtObject {
    id: fakeBar
    property string fontFamily: "monospace"
    property color barForeground: Color.foreground
    property bool vertical: false
    property int barSize: 26
    property var shell: null
    property var moduleWidgets: function(id) { return [] }
  }

  TestCase {
    name: "VesperThemes"
    when: windowShown

    readonly property var locked: ({ allowed: false, remaining_secs: 0, lock_reason: "daily_limit", next_allowed: "07:00" })
    readonly property var limits: [
      { label: "All Games", match_type: "category", match_value: "games", action: "limit", daily_limit_secs: 3600, used_secs_today: 0, remaining_secs: 3600, allowed_now: true },
      { label: "Fun time", match_type: "fun", match_value: "fun", action: "limit", daily_limit_secs: 3600, used_secs_today: 3360, remaining_secs: 240, allowed_now: true, members: ["Minecraft", "YouTube"] },
      { label: "Videos", match_type: "web", match_value: "youtube.com", action: "limit", daily_limit_secs: 1800, used_secs_today: 1800, remaining_secs: 0, allowed_now: false, members: ["youtube.com"] },
      { label: "Chat Apps", match_type: "category", match_value: "chat", action: "block", daily_limit_secs: null, used_secs_today: 0, remaining_secs: 0, allowed_now: false }
    ]
    readonly property var games: [
      { app_key: "steam:413150", label: "Stardew Valley", source: "steam", allowed_now: false },
      { app_key: "steam:105600", label: "Terraria", source: "steam", allowed_now: true, remaining_secs: 200 }
    ]
    readonly property var ai: ({ enabled: true, host: "studio", dns: "studio.example.ts.net", revision: 1, preferred_harness: "pi", models: [
      { recipe: "a", name: "Qwen Coder", unit: "active", active: true }, { recipe: "b", name: "Gemma Small", unit: "inactive", active: false }] })
    readonly property var asked: ({ pending_requests: 1, request_eligibility: { allowed: false, reason: "pending_request" } })

    readonly property var trays: ({
      "limits": { children: [kid("alex", { active_app_limits: limits, requestable_games: games, active_web_rules_count: 3 })] },
      "asked": { children: [kid("alex", Object.assign({ active_app_limits: limits }, asked))] },
      "ai": { children: [kid("alex", { local_ai: ai, time_bank_mins: 20 })] },
      "five-minutes": { children: [kid("alex", { focus_mode: { active: true, reason: "Homework", pause_budget: true } }, { remaining_secs: 240, warning_level: "five_min" })] },
      "used-up": { children: [kid("alex", {}, locked)] },
      "parent": { is_admin: true, caller_is_child: false, children: [
        kid("alex", asked), kid("maya", {}, locked), kid("noah", {}, Object.assign({}, locked, { lock_reason: "manual_lock" })), kid("ruby", { focus_mode: { active: true, reason: "Homework" } })
      ], pending_requests: [{ id: "a1b2c3d4-0000-4000-8000-000000000001", username: "alex", kind: "more_time", requested_mins: 20, note: "please", status: "pending" }] }
    })
    readonly property var overlays: ({
      "lock": { mode: "lock", enforced: true, targetUser: "alex" },
      "lock-busy": { mode: "lock", enforced: true, targetUser: "alex" },
      "lock-ask": { mode: "lock", enforced: true, targetUser: "alex" },
      "lock-app": { mode: "app_blocked", appKey: "steam:413150", appLabel: "Stardew Valley", message: "Stardew Valley is not allowed right now." },
      "lock-pair": { mode: "pair_request", pairCode: "418220", hubName: "Family Hub" }
    })

    function kid(username, status, access) {
      return Object.assign({
        child: { uid: 1003, username: username, display_name: username[0].toUpperCase() + username.slice(1), enabled: true },
        online: true, session_locked: false, idle: false, active_grants: [], pending_requests: 0, app_usage_today: [], active_app_limits: [], requestable_games: [],
        access: Object.assign({ allowed: true, active_secs_today: 2700, daily_limit_secs: 7200, bonus_secs_today: 0, remaining_secs: 4500, lock_reason: null, warning_level: "none", window_ends_at: "20:00" }, access)
      }, status)
    }

    function create(file, properties) {
      var component = Qt.createComponent("../../" + file)
      compare(component.status, Component.Ready, component.errorString())
      return component.createObject(stage, properties || {})
    }

    function service(payload) {
      var answer = Object.assign({ managed: true, is_admin: false, caller_is_child: true, daemon_version: "1.0.0", client_version: "1.0.0", pending_requests: [] }, payload)
      var svc = create("Service.qml", { hasPiHarness: true, hasOmpHarness: true })
      svc.familyState = Model.parseStatusResponse(JSON.stringify({ type: "ok", data: { kind: "status", payload: answer } }))
      fakeBar.shell = ({ services: ({ "dev.deusvult.vesper": svc }) })
      return svc
    }

    // Every visible text under an item, with its opacity. What can't be used now may be faint, and so may the hint in an
    // empty field: Omarchy's TextField fixes its color.
    function texts(item, opacity, found) {
      if (!item.visible || item.opacity === 0 || !item.enabled) return found
      if (item.lineCount !== undefined && item.selectionStart === undefined && item.text !== item.parent.placeholderText && /[A-Za-z0-9]/.test(item.text) && item.width > 0) found.push({ item: item, opacity: opacity * item.opacity })
      for (var child of item.children) texts(child, opacity * item.opacity, found)
      return found
    }

    function popout(item) {
      for (var child of item.children) {
        if (child.fittedContentWidth) return child
        var inside = popout(child)
        if (inside) return inside
      }
      return null
    }

    function luminance(rgb) {
      var [r, g, b] = rgb.map(v => v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4))
      return 0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    function faint(root, name) {
      wait(20)
      var image = grabImage(harness), found = texts(root, 1, []), bad = []
      verify(found.length > 2, name + " drew almost nothing")
      for (var { item, opacity } of found) {
        var width = Math.min(item.width, item.implicitWidth)
        var left = item.horizontalAlignment === Text.AlignHCenter ? (item.width - width) / 2 : item.horizontalAlignment === Text.AlignRight ? item.width - width : 0
        var at = item.mapToItem(harness, left, item.height / 2), x = Math.max(0, Math.round(at.x) - 3), y = Math.round(at.y)
        var behind = [image.red(x, y), image.green(x, y), image.blue(x, y)].map(v => v / 255), alpha = item.color.a * opacity
        var drawn = [item.color.r, item.color.g, item.color.b].map((v, i) => v * alpha + behind[i] * (1 - alpha))
        var [low, high] = [luminance(behind), luminance(drawn)].sort((a, b) => a - b), contrast = (high + 0.05) / (low + 0.05)
        if (contrast < 3) bad.push(name + ": \"" + item.text.slice(0, 40) + "\" has a contrast of " + contrast.toFixed(1))
      }
      image.save(harness.dir + "/" + name + ".png")
      return bad
    }

    function test_every_text_is_readable_in_every_theme() {
      var request = new XMLHttpRequest(), bad = []
      request.open("GET", "file://" + harness.dir + "/themes.json", false)
      request.send()
      var themes = JSON.parse(request.responseText)
      Style.reduceMotion = true
      verify(Object.keys(themes).length > 40)
      for (var theme in themes) {
        Color.loadColors(Object.entries(themes[theme]).map(([key, value]) => key + " = \"" + value + "\"").join("\n"))
        for (var state in trays) {
          var svc = service(trays[state]), panel = create("Panel.qml", { bar: fakeBar })
          panel.open()
          panel.showGamePicker = state === "limits"
          var card = popout(panel)
          card.width = Qt.binding(() => card.contentWidth)
          card.height = Qt.binding(() => card.contentHeight)
          bad = bad.concat(faint(card, theme + "--" + state))
          panel.destroy(); svc.destroy(); wait(5)
        }
        harness.lock = true
        for (state in overlays) {
          svc = service({ children: [kid("alex", { requestable_games: games }, overlays[state].enforced ? locked : {})] })
          var overlay = create("Overlay.qml", { shell: fakeBar.shell, width: stage.width, height: stage.height })
          overlay.open(JSON.stringify(overlays[state]))
          if (state === "lock-ask") overlay.showPinForm = false
          if (state === "lock-busy") {
            overlay.showPinForm = true
            overlay.desk = { active: true, layout: ["one"], monitors: ["one"], real: 1, inputs: ["k"], mice: false, keyboards: true }
            overlay.typedHere = false
          }
          bad = bad.concat(faint(overlay, theme + "--" + state))
          overlay.destroy(); svc.destroy(); wait(5)
        }
        harness.lock = false
      }
      verify(bad.length === 0, "\n" + bad.join("\n"))
    }
  }
}
