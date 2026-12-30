pragma ComponentBehavior: Bound
import QtQuick
import Quickshell
import Quickshell.Hyprland
import Quickshell.Io
import Quickshell.Wayland
import qs.Commons
import qs.Commons as Commons
import qs.Ui as Ui
import "lib/Model.js" as Model

// Fullscreen Time's Up / Downtime / Parent PIN Unlock overlay for
// dev.deusvult.vesper.
Item {
  id: root

  property var shell: null
  property var manifest: null
  property bool opened: false

  readonly property string pluginId: (manifest && manifest.id) ? String(manifest.id) : "dev.deusvult.vesper"
  // A theme may leave its menus without a background. The text is then meant for the theme's own.
  readonly property color surfaceBackground: Commons.Color.menu.background.a > 0 ? Commons.Color.menu.background : Commons.Color.background
  readonly property color lockBackground: Qt.alpha(surfaceBackground, 1)
  readonly property color surfaceForeground: Commons.Color.menu.text
  readonly property color surfaceScrim: Commons.Color.menu.scrim
  readonly property color surfaceAccent: Commons.Color.accent
  readonly property color surfaceUrgent: Model.readable(Commons.Color.urgent, 1, surfaceForeground, [lockBackground])
  readonly property var famService: {
    if (!root.shell) return null
    var map = root.shell.services
    if (typeof root.shell.serviceFor === "function") return root.shell.serviceFor(root.pluginId)
    return map ? (map[root.pluginId] || null) : null
  }
  readonly property var famState: famService && famService.familyState ? famService.familyState : Model.defaultState()
  readonly property bool requestBlocked: Model.isRequestBlocked(famState)
  readonly property string requestBlockedHint: Model.requestBlockHint(famState, strings)

  readonly property bool actionBusy: Boolean(famService && famService.actionBusy)
  readonly property bool canSend: !waitingApproval && !requestBlocked && !actionBusy

  property string mode: "status"
  property string reason: ""
  property string appKey: ""
  property string appLabel: ""
  property string targetUser: ""
  property string message: ""
  property string pairCode: ""
  property string hubName: ""
  property bool enforced: false
  readonly property bool held: opened && enforced && famState.managed && !famState.allowed
  // Really on screen: the enforced lock for a blocked child, drawn by the compositor, not merely summoned.
  readonly property bool lockOnScreen: held && deskKnown && deskActive && proven && overlayWindow.contentRevealed
  // What vesperd is told: "shown", or why that can't be said, which parents see if the child is logged out for it.
  readonly property string lockReport: !held ? "" : lockOnScreen ? "shown" : silence > 0 ? "no-answer" : desk && !desk.active ? "away" : missing
  property string missing: ""      // what the last failed check lacked

  // The lock screen is reported only once it is really in use: freshly drawn on every monitor that is on, holding the
  // keyboard, and under the pointer. prove() starts over when the lock opens, the desktop comes back to the screen, a
  // monitor lights up or leaves, an input device appears or the computer wakes. Until it succeeds nothing is reported.
  //
  // Hyprland hands the keyboard and the pointer to a window only when something changes, so prove() opens a clear
  // helper window over every monitor for a moment. It takes both, and closing it gives them to the lock window under
  // the pointer. Nothing it receives proves anything.
  property var desk: null          // Model.parseDesk's last answer
  property bool deskKnown: false   // and whether it is recent
  property double watchRanAt: 0    // when the watch last wrote a line, in seconds since the computer started
  property bool woke: false        // the computer has slept since the last answer
  property bool proven: false
  property bool helping: false     // the helper windows are open
  property int helperFrames: 0
  property bool hasKeyboard: false
  property bool hasPointer: false
  property var frames: ({})        // monitor name -> lock frames drawn since prove()
  readonly property bool deskActive: desk !== null && desk.active
  readonly property string formScreen: overlayWindow.screen ? overlayWindow.screen.name : ""
  signal redraw()

  onHeldChanged: { desk = null; deskKnown = false; proven = false; helping = false; answerLate = false; readsWithoutInputs = 0; silence = 0; missing = ""; wanted = false; sorting = false; asking = false; if (held) lockNumber = Date.now(); deskWatch.running = held; dropRule.running = !held; dropAgain.tries = 0; dropAgain.running = !held; leaving = !held }
  // A shell that ended during a lock left its rules, and its marks on the windows, which a reload doesn't remove. The
  // next one needs them until its own lock is there, so it removes them only once vesperd has said for a second that no block is on.
  // This goes by famState alone: other properties of the service may change just before it.
  readonly property bool leftoversGo: !lockNumber && (famState.managed ? famState.allowed : famState.isAdmin || (famState.daemonReachable && !famState.errorMessage))
  onLeftoversGoChanged: if (!leftoversGo) { dropRule.running = false; dropAgain.running = false }
  Timer { objectName: "leftoversTimer"; interval: 1000; running: root.leftoversGo; onTriggered: { dropRule.running = true; dropAgain.running = true } }
  onFormScreenChanged: if (held && deskActive) prove()

  // Around a console switch the desktop is briefly called active while its input devices are gone. If they stay
  // away, the computer has none.
  property int readsWithoutInputs: 0

  // The watch writes a line on every turn, whether or not Hyprland answers in time, and stands still while the
  // computer sleeps. So after a long gap between two lines the computer has just woken up. The watch gives up on
  // Hyprland well before that. The time comes from the line, because a busy shell may read it late.
  function watchRan(at) {
    if (!(at - watchRanAt < 25)) woke = true
    watchRanAt = at
  }

  function deskSeen(now) {
    deskTimer.restart()
    silence = 0
    readsWithoutInputs = now.active && now.inputs.length === 0 ? readsWithoutInputs + 1 : 0
    if (readsWithoutInputs > 0 && readsWithoutInputs < 5) now.active = false
    var slept = woke
    woke = false
    // Another lock, such as Omarchy's own, holds the keyboard and the pointer, so the desktop isn't in use. An older
    // vesperd doesn't look for that lock itself and still needs the reports.
    if (now.locked && Model.needsPluginReload("0.18.19", famState.daemonVersion)) now.active = false
    var was = desk
    desk = now
    // When one of several monitors leaves, its lock window may take the keyboard with it.
    var left = was !== null && now.layout.length > 0 && was.layout.some(function(name) { return now.layout.indexOf(name) < 0 })
    if (!now.active) { proven = false; helping = false; missing = "" }
    else if (slept || left || (now.ruleIsNew && !proven) || Model.deskGained(was, now) || (helping && String([was.layout, was.monitors]) !== String([now.layout, now.monitors]))) prove()
    else settle()
    // The windows need sorting for a new rule. An open helper has done that, and a claim made anew under it would hide
    // that the keyboard came back. It would also take the PIN someone is typing, so a proven lock sorts them itself.
    if (now.ruleIsNew && proven) { sorting = true; ask() }
    // Last, so that nothing is reported on what was true before a silence.
    deskKnown = true
  }

  function prove() {
    proven = false
    frames = ({})
    tryAgain()
  }

  // The frames the lock has drawn since prove() still count. A slow computer may need a while for each.
  function tryAgain() {
    hasKeyboard = false
    hasPointer = false
    helperFrames = 0
    helping = true
    proveTimer.restart()
    redraw()
  }

  // Both return whether that window should draw again. A second frame is drawn only after the compositor has answered
  // the first, so two of them show it is listening.
  function lockDrawn(name) {
    if (proven || !deskActive) return false
    frames[name] = (frames[name] || 0) + 1
    settle()
    return !proven && frames[name] < 2
  }

  function helperDrawn(name) {
    if (!helping || name !== formScreen) return false
    helperFrames += 1
    settle()
    return helperFrames < 2
  }

  // When the desktop leaves the screen, Qt takes the focus from a window's content and gives it back late or never.
  // The keys still arrive after the return, in any of these windows, so each keeps its focus. Qt ignores this while
  // another window has the keyboard.
  signal focusLost()
  function keepFocus(item) { if (held && item.Window.contentItem) item.Window.contentItem.focus = true }

  // Only what arrives after the helper has closed counts.
  function keyboardChanged(on) { typedHere = on; hasKeyboard = on && !helping; if (on && !sorting) wanted = false; settle() }
  function pointerEntered() { if (!helping) { hasPointer = true; settle() } }

  function allDrawn() { return desk.monitors.every(function(name) { return frames[name] >= 2 }) }

  function settle() {
    if (!held || proven || !deskActive || !allDrawn()) return
    if (helping && helperFrames >= 2) helping = false
    if (!helping) proven = (hasKeyboard || !desk.keyboards) && (hasPointer || !desk.mice)
    if (proven) missing = ""
  }

  // Omarchy's menus and notifications are on the lock's layer. A rule for Hyprland keeps Vesper's windows in front, and
  // the watch sets it again after a reload of Hyprland's settings. Its last answer may come after the lock has ended,
  // so each lock has a number, and its rule doesn't come back once it is over. The helper needs a place of its own in
  // front of the lock: Hyprland lists a new window before it knows the window's rule, which leaves it behind its equals.
  //
  // The other rule hides every program from the mouse and the keyboard. Without it, one under the pointer gets both when
  // a monitor is plugged in, or after a console switch: Hyprland gives them back to the program that had them last,
  // whatever claim a window like the lock has, and long before the lock could cover a new monitor. It must be off when
  // the lock closes, because only then does Hyprland look for the program to give the keyboard to. An answer from
  // hyprctl would come too late, so a last window opens for a moment, and Hyprland ends that rule when it sees it.
  // The watch turns it on again if that happens during a lock, as when a lock opens while the last one is closing.
  // Hyprland doesn't look at that rule for a fullscreen program, so a new monitor ends fullscreen before it is used.
  //
  // A reload throws the rules away. What is set on a window itself stays, so each program is also hidden that way, and
  // one that opens during the lock as soon as it has.
  property double lockNumber: 0
  // The mouse may be over a program already, so Hyprland looks again after raising the one that is on top anyway.
  readonly property string hidePrograms: `local top for _, window in ipairs(hl.get_windows()) do hl.dispatch(hl.dsp.window.set_prop({ prop = "no_focus", value = "1", window = window })) top = window end if top then hl.dispatch(hl.dsp.window.alter_zorder({ mode = "top", window = top })) end`
  readonly property string showPrograms: `for _, window in ipairs(hl.get_windows()) do hl.dispatch(hl.dsp.window.set_prop({ prop = "no_focus", value = "unset", window = window })) end`
  // After a lock, its last window makes Hyprland look for a program to give the keyboard to. A shell that starts has no
  // such window. This moves neither the keyboard nor the mouse of someone who is using them.
  readonly property string lookAgain: `local top = hl.get_active_window() if not top then for _, window in ipairs(hl.get_windows()) do top = window end end if top then hl.dispatch(hl.dsp.window.alter_zorder({ mode = "top", window = top })) end`
  readonly property string endFullscreen: `for _, window in ipairs(hl.get_windows()) do if window.fullscreen > 0 then hl.dispatch(hl.dsp.window.fullscreen_state({ internal = 0, client = 0, window = window })) end end`
  readonly property string frontRule: `if vesper_over ~= ${lockNumber} and not (vesper_front and vesper_front:is_enabled() and vesper_away and vesper_away:is_enabled()) then vesper_front = hl.layer_rule({ name = "vesper-front", match = { namespace = "dev-deusvult-vesper(-cover)?" }, order = -1000 }) vesper_helper = hl.layer_rule({ name = "vesper-helper", match = { namespace = "dev-deusvult-vesper-helper" }, order = -1001 }) vesper_away = hl.window_rule({ name = "vesper-away", match = { class = ".*" }, no_focus = true }) vesper_away:set_enabled(true) vesper_leaving = vesper_leaving or hl.on("layer.opened", function(opened) if opened.namespace == "dev-deusvult-vesper-leaving" and vesper_away then vesper_away:set_enabled(false) ${showPrograms} end end) vesper_plugged = vesper_plugged or hl.on("monitor.added", function() if vesper_away and vesper_away:is_enabled() then ${endFullscreen} end end) vesper_opened = vesper_opened or hl.on("window.open", function() if vesper_away and vesper_away:is_enabled() then ${hidePrograms} end end) ${hidePrograms} return "new" end`
  Process {
    id: dropRule
    objectName: "dropRule"
    command: ["/usr/bin/timeout", "15", "/usr/bin/hyprctl", "eval", `vesper_over = ${root.lockNumber} if vesper_front then vesper_front:set_enabled(false) end if vesper_helper then vesper_helper:set_enabled(false) end if vesper_away then vesper_away:set_enabled(false) end ${root.showPrograms}${root.lockNumber ? "" : " " + root.lookAgain}`]
    onExited: function(exitCode) { if (exitCode === 0 && dropAgain.tries > 0) dropAgain.stop() }
  }
  // Once more, because a reload in between makes Hyprland forget that number, and the last answer comes within 15
  // seconds. A busy Hyprland may not answer at all, so it is asked until it does, for a few minutes.
  Timer {
    id: dropAgain
    objectName: "dropAgain"
    property int tries: 0
    interval: 20000
    repeat: true
    onTriggered: { tries += 1; dropRule.running = true; if (tries >= 10) stop() }
  }

  // A window behind the lock still takes the keyboard when it opens. The form takes it back by dropping its claim and
  // making it anew. Hyprland hears of each step with the next frame, so a step lasts until a frame that was begun after
  // it is drawn.
  property bool typedHere: false   // one of the lock's windows has the keyboard
  property bool wanted: false      // the claim is about to be dropped, unless the keyboard comes back first
  property bool sorting: false     // or to put the windows in order, whoever has the keyboard
  property bool asking: false      // the claim is dropped
  property int askFrames: 2        // drawn since the last step; the first may have been begun before
  onAskingChanged: { wanted = false; sorting = false; askFrames = 0; overlayRoot.Window.window?.update() }
  // After a console switch, or while the screen is off, nothing may be drawn for a long time. A claim that is dropped
  // then stays dropped, and a new window could take the keyboard. So it's dropped only while frames are drawn.
  function ask() {
    if (wanted || asking) return
    wanted = true
    askFrames = 0
    overlayRoot.Window.window?.update()
  }
  function askDrawn() {
    if (askFrames >= 2) return
    askFrames += 1
    if (askFrames < 2) overlayRoot.Window.window?.update()
    else asking = wanted
  }
  Timer {
    objectName: "askTimer"
    interval: root.asking ? 5000 : 200
    repeat: true
    running: root.held && root.deskActive && !root.desk.locked && !root.helping && (root.asking || (root.desk.keyboards && !root.typedHere))
    onTriggered: {
      if (!root.typedHere && !root.pinFromVesperd) pinInput.text = ""   // the rest of the PIN went elsewhere, so it starts over
      if (root.asking) root.asking = false
      else root.ask()
    }
  }

  // The helper closes by itself once it is drawn, but never stays longer than this. A lock that isn't proven yet tries
  // again. A busy computer needs a while for both, and a new try throws away the keyboard and the pointer.
  Timer {
    id: proveTimer
    objectName: "proveTimer"
    interval: root.helping ? 45000 : 30000
    repeat: true
    running: root.held && root.deskActive && !root.proven
    onTriggered: {
      if (root.helping) { root.helping = false; return }
      root.missing = !root.allDrawn() ? "not-drawn" : !root.hasKeyboard && root.desk.keyboards ? "no-keyboard" : "no-pointer"
      root.tryAgain()
    }
  }

  // Without an answer for this long, nothing is reported. A late answer that shows no change is enough to go on. The
  // watch asks every second by itself, so it starts afresh only when it seems to hang.
  property int silence: 0
  Timer {
    id: deskTimer
    objectName: "deskTimer"
    interval: 10000
    repeat: true
    running: root.held
    onTriggered: {
      root.deskKnown = false
      root.silence += 1
      if (root.silence % 3 === 0) { deskWatch.running = false; deskWatch.running = true }
    }
  }

  // A reload of Hyprland's settings throws the rules away, and the watch may need a second or more to notice. So they
  // are set again as soon as Hyprland says so. The windows keep their places meanwhile, and only one that opened in
  // between can be in front of the lock. Without one the claim stays as it is: someone who reloads again and again
  // would otherwise have it dropped as often.
  //
  // Hyprland's own answers to a new program and a new monitor are lost with the rules, so the shell gives them too.
  // However fast the events come, each hyprctl runs once at a time, and once more for what it may have missed.
  Connections {
    target: Hyprland
    function onRawEvent(event) {
      if (!root.held) return
      var answer = ({ openwindow: hideNew, monitoradded: shrinkNew, configreloaded: rearm })[event.name]
      if (!answer) return
      answer.again = answer.running
      answer.running = true
    }
  }
  function answered(process) { process.running = process.again && held; process.again = false }
  Process {
    id: hideNew
    objectName: "hideNew"
    property bool again: false
    command: ["/usr/bin/timeout", "15", "/usr/bin/hyprctl", "eval", `if vesper_over ~= ${root.lockNumber} then ${root.hidePrograms} end`]
    onExited: root.answered(hideNew)
  }
  Process {
    id: shrinkNew
    objectName: "shrinkNew"
    property bool again: false
    command: ["/usr/bin/timeout", "15", "/usr/bin/hyprctl", "eval", `if vesper_over ~= ${root.lockNumber} then ${root.endFullscreen} end`]
    onExited: root.answered(shrinkNew)
  }
  Process {
    id: rearm
    objectName: "rearm"
    property bool again: false
    command: ["/usr/bin/timeout", "15", "/usr/bin/hyprctl", "repl", `if (function() ${root.frontRule} end)() then local place, last = "", 0 for _, layer in ipairs(hl.get_layers()) do local here = layer.monitor.name .. " " .. layer.layer local rank = layer.namespace == "dev-deusvult-vesper-helper" and 2 or (layer.namespace == "dev-deusvult-vesper" or layer.namespace == "dev-deusvult-vesper-cover") and 1 or 0 if here == place and rank < last then return "new" end place, last = here, rank end end`]
    stdout: SplitParser { onRead: function(line) { if (/^new/.test(line) && root.held && root.deskActive) root.sortWindows() } }
    onExited: root.answered(rearm)
  }

  function sortWindows() {
    if (proven) { sorting = true; ask() }
    else prove()
  }

  // Full paths, so nothing else in the child's PATH can answer.
  Process {
    id: deskWatch
    objectName: "deskWatch"
    // The uptime also counts sleep.
    command: ["/usr/bin/sh", "-c", `while :; do a=$(/usr/bin/loginctl show-session "\${XDG_SESSION_ID:-auto}" -p Active --value); h=$(/usr/bin/timeout 15 /usr/bin/hyprctl -j --batch 'monitors ; devices ; locked ; repl ${root.frontRule}'); read -r up on < /proc/uptime; printf '%s %s\\t\\t\\t%s' "$up" "$a" "$h" | /usr/bin/tr '\\n' '\\t'; echo; /usr/bin/sleep 1; done`]
    stdout: SplitParser {
      onRead: function(line) {
        var time = line.indexOf(" ")
        root.watchRan(Number(line.slice(0, time)))
        var now = Model.parseDesk(line.slice(time + 1))
        if (now && root.held) root.deskSeen(now)
      }
    }
  }

  onLockReportChanged: if (famService && typeof famService.setLockReport === "function") famService.setLockReport(lockReport)
  Component.onDestruction: if (famService && typeof famService.setLockReport === "function") famService.setLockReport("")
  property int graceRemaining: 0
  property bool logsOut: false
  property int selectedMinutes: 30
  property bool showPinForm: false

  // On a child's desktop vesperd reads the PIN from the keyboard while the form is open, unless it has letters.
  // An older vesperd can't.
  property bool pinHasLetters: false
  property bool pinWaits: false    // until someone clicks or presses a key
  property int pinRefusals: 0
  property int pinFailures: 0      // since the lock screen opened
  readonly property bool pinFromVesperd: famState.callerIsChild && famState.readsPin && !pinHasLetters
  readonly property bool pinWanted: opened && showPinForm && mode !== "pair_request" && pinFromVesperd && !pinWaits && famService !== null
  readonly property string pinBox: (famService && famService.pinBox) || ""
  readonly property bool pinClosed: showPinForm && pinFromVesperd && pinWaits
  readonly property bool pinUnavailable: pinFromVesperd && !pinWaits && pinRefusals >= 2
  onPinWantedChanged: {
    pinRefusals = 0
    if (pinWanted) famService.openPinBox(selectedMinutes, appKey)
    else if (famService) famService.closePinBox()
  }
  onSelectedMinutesChanged: if (pinWanted) famService.tellPinBox(selectedMinutes)
  // The box that takes letters serves one PIN, for a minute at most. After that vesperd reads again.
  onShowPinFormChanged: if (!showPinForm) pinHasLetters = false
  Timer {
    id: letterTimer
    objectName: "letterTimer"
    interval: 60000
    running: root.pinHasLetters
    onTriggered: { root.feedbackText = ""; root.pinHasLetters = false }
  }
  onPinBoxChanged: {
    if (!pinWanted) return
    if (pinBox === "reading") pinRefusals = 0
    else if (pinBox === "unavailable") pinRefusals += 1
    else if (pinBox === "failed" || (pinBox === "waited" && !held)) pinWaits = true
    else if (pinBox === "escape") {
      if (enforced) showPinForm = false
      else dismiss()
    } else if (pinBox === "letter") {
      pinHasLetters = true
      feedbackOk = true
      feedbackText = strings.t("pin.fromTheStart")
      Qt.callLater(function() { pinInput.forceActiveFocus() })
    }
  }

  // Something else may have the keyboard for a moment, as after a console switch. vesperd gives it back after a while
  // without a key, and on a lock screen it takes it again: a key could go to a menu instead of opening the box.
  Timer {
    objectName: "pinRetry"
    interval: root.pinBox === "waited" ? 500 : 4000    // vesperd waits out its pause
    repeat: true
    running: root.pinWanted && (root.pinBox === "unavailable" || root.pinBox === "waited")
    onTriggered: root.famService.openPinBox(root.selectedMinutes, root.appKey)
    Component.onDestruction: if (root.pinWanted) root.famService.closePinBox()
  }
  property string feedbackText: ""
  property bool feedbackOk: false
  property bool waitingApproval: false

  Commons.Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  function open(payloadJson) {
    var payload = Model.parseOverlayPayload(payloadJson)
    // A lock screen stays until the child may continue. Nothing they can close may take its place.
    var again = opened && enforced
    if (again && (!payload.enforced || payload.onlyIfClosed)) return
    mode = payload.mode
    reason = payload.reason
    appKey = payload.appKey
    appLabel = payload.appLabel
    targetUser = payload.targetUser !== "" ? payload.targetUser : (famState.username || "")
    message = payload.message
    pairCode = payload.pairCode
    hubName = payload.hubName
    enforced = payload.enforced
    graceRemaining = payload.graceSecs
    logsOut = payload.logsOut
    graceTimer.restart()
    // vesperd announces a lock that may be on display already. What is being typed there stays.
    if (again) return
    // The lock screen asks for a phone's approval first, or for the PIN when no phone can answer.
    showPinForm = payload.mode === "pin" || (payload.mode === "lock" && !famState.phoneCanApprove)
    selectedMinutes = 30
    feedbackText = ""
    feedbackOk = false
    waitingApproval = false
    pinInput.text = ""
    noteInput.text = ""
    pinHasLetters = false
    pinWaits = false
    pinFailures = 0
    opened = true

    Qt.callLater(function() {
      if (root.showPinForm) pinInput.forceActiveFocus()
      else overlayRoot.forceActiveFocus()
    })
  }

  // The shell calls this too.
  function close() {
    if (held) return
    opened = false
    graceTimer.stop()
    pinInput.text = ""
    noteInput.text = ""
    waitingApproval = false
  }

  function dismiss() {
    if (held) return
    close()
    if (root.shell && typeof root.shell.hide === "function") {
      root.shell.hide(root.pluginId)
    }
  }

  function fail(why) {
    feedbackOk = false
    feedbackText = why
  }

  function submitRequest() {
    if (!famService) return fail(strings.t("status.offline"))
    if (requestBlocked) return fail(requestBlockedHint)
    var isAppRequest = (mode === "app_blocked" || mode === "request") && appKey !== ""
    var kind = isAppRequest
      ? "unlock-app"
      : ((reason === "outside_allowed_hours" || Model.generalRequestKind(famState) === "downtime-bypass")
        ? "downtime-bypass" : "more-time")
    var target = isAppRequest ? appKey : ""
    if (famService.submitTimeRequest(selectedMinutes, kind, noteInput.text, target)) {
      waitingApproval = true
      feedbackOk = true
      feedbackText = strings.t("request.sent")
    }
  }

  function submitPin() {
    if (pinWaits) { feedbackText = ""; pinWaits = false; return }
    if (pinFromVesperd) return famService ? famService.tellPinBox("enter") : fail(strings.t("status.offline"))
    var candidate = pinInput.text
    pinInput.text = ""
    pinHasLetters = false
    if (!Model.validatePinInput(candidate)) return fail(strings.t("pin.invalid"))
    if (!famService) return fail(strings.t("status.offline"))
    famService.submitPinUnlock(candidate, selectedMinutes, targetUser, appKey)
  }

  Connections {
    target: root.famService
    ignoreUnknownSignals: true
    function onStatusUpdated(nextState) {
      if (nextState && !Model.isRequestBlocked(nextState)) {
        root.waitingApproval = false
      }
    }
    function onRequestSent(ok, msg) {
      root.feedbackOk = ok
      root.feedbackText = ok ? strings.t("request.sent") : Model.sanitizePlainText(msg, 140)
      if (!ok) root.waitingApproval = false
    }
    // Hyprland gets no keys while vesperd reads them, so to the desktop nobody seems to be there.
    function onPinKeyPressed() {
      pinKeyTimer.restart()
      if (wakeTimer.running) return
      Quickshell.execDetached(["omarchy-brightness-display", "on"])
      wakeTimer.start()
    }
    function onPinUnlockFinished(ok, msg) {
      root.feedbackOk = ok
      root.feedbackText = Model.sanitizePlainText(msg, 140)
      if (ok) {
        root.enforced = false
        root.close()
      } else root.pinFailures += 1
    }
  }

  // To Omarchy this is someone at the computer: its screensaver ends, and its lock waits.
  Timer { id: pinKeyTimer; objectName: "pinKeyTimer"; interval: 5000 }
  // The screen can go dark between any two keys, but one command a second is enough.
  Timer { id: wakeTimer; interval: 1000 }
  IdleInhibitor {
    objectName: "idleInhibitor"
    window: overlayWindow
    enabled: pinKeyTimer.running
  }

  Timer {
    id: graceTimer
    interval: 1000
    repeat: true
    onTriggered: {
      if (root.graceRemaining > 0) root.graceRemaining -= 1
      else graceTimer.stop()
    }
  }

  // The keyboard follows the pointer to a cover, and the helper takes it for a moment. What is typed there still
  // belongs in the form.
  readonly property var typedInto: pinClosed ? [overlayRoot] : pinInput.focus && !pinFromVesperd ? [pinInput] : noteInput.focus ? [noteInput] : []

  // The form is on one monitor and every other one gets a plain cover. The covers let the form open first, but don't
  // wait long.
  property bool answerLate: false
  Timer {
    objectName: "answerTimer"
    interval: 5000
    running: root.held && root.desk === null
    onTriggered: root.answerLate = true
  }
  Variants {
    model: Quickshell.screens
    Ui.OverlayWindow {
      id: cover
      required property var modelData
      objectName: "cover"
      screen: modelData
      shown: root.held && (root.desk !== null || root.answerLate)
        && (modelData.name !== root.formScreen || !overlayWindow.backingWindowVisible)
      shownKeyboardFocus: WlrKeyboardFocus.Exclusive
      Component.onCompleted: WlrLayershell.namespace = "dev-deusvult-vesper-cover"

      Rectangle {
        id: sheet
        anchors.fill: parent
        color: root.lockBackground
        focus: true
        Keys.forwardTo: root.typedInto
        readonly property bool active: Window.active
        onActiveChanged: {
          root.keyboardChanged(active)
          if (!active) root.focusLost()
        }
        HoverHandler { onHoveredChanged: if (hovered) root.pointerEntered() }
        Connections {
          target: sheet.Window.window
          function onFrameSwapped() { if (cover.contentRevealed && root.lockDrawn(cover.modelData.name)) sheet.Window.window.requestUpdate() }
        }
        Connections {
          target: root
          function onRedraw() { sheet.Window.window?.requestUpdate() }
          function onFocusLost() { root.keepFocus(sheet) }
        }
      }
    }
  }

  Variants {
    model: Quickshell.screens
    Ui.OverlayWindow {
      id: helper
      required property var modelData
      objectName: "helper"
      screen: modelData
      shown: root.held && root.helping
      shownKeyboardFocus: modelData.name === root.formScreen ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None
      Component.onCompleted: WlrLayershell.namespace = "dev-deusvult-vesper-helper"
      onBackingWindowVisibleChanged: if (backingWindowVisible) root.keepFocus(pane)

      Item {
        id: pane
        anchors.fill: parent
        focus: true
        Keys.forwardTo: root.typedInto
        Connections {
          target: pane.Window.window
          function onFrameSwapped() { if (root.helperDrawn(helper.modelData.name)) pane.Window.window.requestUpdate() }
        }
        Connections {
          target: root
          function onRedraw() { pane.Window.window?.requestUpdate() }
        }
      }
    }
  }

  Ui.OverlayWindow {
    id: overlayWindow
    objectName: "overlayWindow"
    shown: root.opened
    shownLayer: WlrLayer.Overlay
    shownKeyboardFocus: !root.opened ? WlrKeyboardFocus.None : root.asking ? WlrKeyboardFocus.OnDemand : WlrKeyboardFocus.Exclusive
    // Assigned here because the QML test stubs can't declare attached properties. The first open comes later.
    Component.onCompleted: WlrLayershell.namespace = "dev-deusvult-vesper"

    Item {
      id: overlayRoot
      anchors.fill: parent
      focus: root.opened

      Keys.onEscapePressed: root.dismiss()
      // Any key opens the PIN box again, and doesn't count as part of the PIN.
      Keys.onPressed: event => { if (root.pinClosed) { event.accepted = true; root.submitPin() } }
      // While Qt moves its focus from one lock window to the next, it drops the keys. A shortcut still gets them, but
      // only from inside a window that is open.
      Shortcut {
        sequences: ["Return", "Enter", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9"]
        context: Qt.ApplicationShortcut
        enabled: root.pinClosed && pinInput.focus && (root.held || overlayRoot.active)
        onActivated: root.submitPin()
      }

      readonly property bool active: Window.active
      onActiveChanged: {
        root.keyboardChanged(active)
        if (!active) root.focusLost()
      }
      HoverHandler { onHoveredChanged: if (hovered) root.pointerEntered() }
      Connections {
        target: overlayRoot.Window.window
        function onFrameSwapped() {
          root.askDrawn()
          if (overlayWindow.contentRevealed && root.lockDrawn(root.formScreen)) overlayRoot.Window.window.requestUpdate()
        }
      }
      Connections {
        target: root
        function onRedraw() { overlayRoot.Window.window?.requestUpdate() }
        function onFocusLost() { root.keepFocus(overlayRoot) }
      }

      // Fullscreen backdrop; clicking outside dismisses only when not hard-enforced. The lock screen's is solid
      // in every theme, so nothing behind it can be watched.
      Rectangle {
        objectName: "backdrop"
        anchors.fill: parent
        color: root.enforced ? root.lockBackground : root.surfaceScrim
        opacity: root.opened ? 1 : 0
        Behavior on opacity {
          NumberAnimation {
            duration: Style.duration(180)
            easing.type: Easing.OutCubic
          }
        }

        MouseArea {
          anchors.fill: parent
          onClicked: root.dismiss()
        }
      }

      // Centered themed dialog card; blocks backdrop click-through.
      Ui.BorderSurface {
        id: card
        objectName: "card"
        anchors.centerIn: parent
        width: Math.min(Style.space(root.mode === "pair_request" ? 440 : 420), parent.width - Style.gapsOut * 2)
        implicitHeight: cardColumn.implicitHeight + contentTopInset + contentBottomInset
        height: Math.min(implicitHeight, parent.height - Style.gapsOut * 2)
        radius: Style.cornerRadius
        color: root.surfaceBackground
        padding: Style.spacing.panelPadding
        borderSpec: root.mode === "pair_request"
          ? Border.surfaceSpec("popups", "border", Commons.Color.popups.border, Math.max(1, Style.space(2)))
          : Border.surfaceSpec("menu", "border", Commons.Color.menu.border, Math.max(1, Style.space(2)))
        scale: root.opened ? 1 : 0.96
        opacity: root.opened ? 1 : 0

        Behavior on scale {
          NumberAnimation {
            duration: Style.duration(180)
            easing.type: Easing.Bezier
            easing.bezierCurve: Style.easeOut
          }
        }
        Behavior on opacity {
          NumberAnimation {
            duration: Style.duration(180)
            easing.type: Easing.OutCubic
          }
        }

        MouseArea {
          anchors.fill: parent
          onClicked: {}
        }

        Column {
          id: cardColumn
          anchors.left: parent.left
          anchors.right: parent.right
          anchors.top: parent.top
          anchors.leftMargin: card.contentLeftInset
          anchors.rightMargin: card.contentRightInset
          anchors.topMargin: card.contentTopInset
          spacing: Style.space(16)

          // Header
          Row {
            width: parent.width
            spacing: Style.space(14)

            Rectangle {
              visible: root.mode === "pair_request"
              width: Style.space(40)
              height: Style.space(40)
              radius: Style.cornerRadius
              color: Qt.alpha(root.surfaceAccent, 0.14)
              border.width: Style.normalBorderWidth
              border.color: Qt.alpha(root.surfaceAccent, 0.45)
              anchors.top: parent.top

              Txt {
                anchors.centerIn: parent
                text: "\u{F0498}"
                color: root.surfaceAccent
                font.pixelSize: Style.font.title
              }
            }

            Column {
              width: root.mode === "pair_request" ? (parent.width - Style.space(54)) : parent.width
              spacing: Style.space(4)

              Txt {
                visible: root.mode === "pair_request"
                width: parent.width
                text: strings.t("admin.pairEyebrow")
                color: root.surfaceAccent
                font.bold: true
                font.letterSpacing: Style.space(1)
              }

              Txt {
                width: parent.width
                text: {
                  if (root.mode === "pair_request") return strings.t("admin.pairCodeTitle").arg(root.hubName !== "" ? root.hubName : "Vesper Hub")
                  if (root.showPinForm && !root.enforced) {
                    return root.appLabel !== "" ? strings.t("pin.unlockAppTitle").arg(root.appLabel) : strings.t("pin.section")
                  }
                  if (root.mode === "request" && root.appLabel !== "") {
                    return strings.t("request.appTitle").arg(root.appLabel)
                  }
                  if (root.mode === "app_blocked") {
                    return strings.t("lock.appBlocked").arg(root.appLabel !== "" ? root.appLabel : strings.t("app.title"))
                  }
                  if (root.reason === "outside_allowed_hours") return strings.t("lock.downtime")
                  if (root.reason === "manual_lock") return strings.t("lock.manual")
                  if (root.reason === "disabled") return strings.t("lock.disabled")
                  return strings.t("lock.dailyLimit")
                }
                wrapMode: Text.WordWrap
                font.pixelSize: Style.font.title
                font.bold: true
              }

              Txt {
                visible: root.mode === "pair_request" || root.message !== "" || root.graceRemaining > 0
                width: parent.width
                text: root.mode === "pair_request"
                  ? strings.t("admin.pairCodeHint")
                  : (root.graceRemaining > 0
                    ? (root.message !== "" ? root.message + " — " : "") + strings.t(root.logsOut ? "lock.graceLogout" : "lock.grace").arg(Commons.I18n.formatNumber(root.graceRemaining))
                    : root.message)
                wrapMode: Text.WordWrap
                opacity: 0.72
              }
            }
          }

          // Incoming Hub Pairing Request (framed 6-digit code card + balanced Accept / Decline)
          Column {
            visible: root.mode === "pair_request"
            width: parent.width
            spacing: Style.space(16)

            Rectangle {
              width: parent.width
              implicitHeight: codeBoxCol.implicitHeight + Style.space(28)
              radius: Style.cornerRadius
              color: Qt.alpha(root.surfaceAccent, 0.10)
              border.width: Style.normalBorderWidth
              border.color: Qt.alpha(root.surfaceAccent, 0.42)

              Column {
                id: codeBoxCol
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.leftMargin: Style.space(16)
                anchors.rightMargin: Style.space(16)
                spacing: Style.space(6)

                Txt {
                  width: parent.width
                  horizontalAlignment: Text.AlignHCenter
                  text: strings.t("admin.pairCodeLabel")
                  opacity: 0.68
                  font.bold: true
                  font.letterSpacing: Style.space(1)
                }

                Txt {
                  width: parent.width
                  horizontalAlignment: Text.AlignHCenter
                  text: root.pairCode
                  font.pixelSize: Math.max(Style.font.displayLarge, Style.space(32))
                  font.bold: true
                  font.letterSpacing: Style.space(4)
                }
              }
            }

            Ui.PanelSeparator {
              foreground: root.surfaceForeground
            }

            Row {
              width: parent.width
              spacing: Style.space(10)

              OverlayBtn {
                width: Math.round((parent.width - Style.space(10)) * 0.62)
                text: strings.t("admin.pairAccept")
                active: true
                enabled: !root.actionBusy
                onClicked: {
                  if (root.famService && root.famService.acceptPairChallenge()) {
                    root.feedbackOk = true
                    root.feedbackText = strings.t("admin.pairAccepted")
                  }
                }
              }

              OverlayBtn {
                width: parent.width - Style.space(10) - Math.round((parent.width - Style.space(10)) * 0.62)
                text: strings.t("admin.pairDecline")
                enabled: !root.actionBusy
                onClicked: {
                  if (root.famService) root.famService.rejectPairChallenge()
                  root.dismiss()
                }
              }
            }
          }

          // Duration selector (+15m / +30m / +1h)
          Row {
            visible: root.mode !== "pair_request"
            width: parent.width
            spacing: Style.space(8)

            Repeater {
              model: [15, 30, 60]
              delegate: OverlayBtn {
                required property int modelData
                width: (parent.width - Style.space(16)) / 3
                text: modelData === 60 ? "+1h" : ("+" + modelData + "m")
                selected: root.selectedMinutes === modelData
                enabled: root.showPinForm || root.canSend
                onClicked: root.selectedMinutes = modelData
              }
            }
          }

          // Kid request section
          Column {
            visible: root.mode !== "pair_request" && !root.showPinForm
            width: parent.width
            spacing: Style.space(8)

            Rectangle {
              visible: root.requestBlocked && root.requestBlockedHint !== ""
              width: parent.width
              implicitHeight: blockHintText.implicitHeight + Style.space(14)
              radius: Style.cornerRadius
              color: Qt.alpha(root.surfaceAccent, 0.12)
              border.width: Style.normalBorderWidth
              border.color: Qt.alpha(root.surfaceAccent, 0.42)

              Txt {
                id: blockHintText
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.margins: Style.space(8)
                wrapMode: Text.WordWrap
                text: root.requestBlockedHint
                font.bold: true
              }
            }

            Ui.TextField {
              id: noteInput
              width: parent.width
              placeholderText: strings.t("request.notePlaceholder")
              maximumLength: Model.MAX_NOTE_LEN
              foreground: root.surfaceForeground
              accent: root.surfaceAccent
              font.family: Style.font.menuFamily
              enabled: root.canSend
              opacity: enabled ? 1.0 : 0.55
              onAccepted: root.submitRequest()
            }

            OverlayBtn {
              width: parent.width
              text: strings.t("request.send")
              active: true
              enabled: root.canSend
              onClicked: root.submitRequest()
            }

            Txt {
              visible: root.famState.phoneCanApprove
              width: parent.width
              text: strings.t("request.phoneHint")
              wrapMode: Text.WordWrap
              opacity: 0.72
            }
          }

          // Parent PIN section (submitted via stdin, never argv)
          Column {
            visible: root.mode !== "pair_request" && root.showPinForm
            width: parent.width
            spacing: Style.space(8)

            Ui.TextField {
              id: pinInput
              // Without a box, nobody types a PIN that vesperd isn't there to read.
              visible: !root.pinFromVesperd || root.pinBox === "reading"
              width: parent.width
              password: true
              maximumLength: 32
              readOnly: root.pinFromVesperd
              placeholderText: strings.t("pin.placeholder")
              foreground: root.surfaceForeground
              accent: root.surfaceAccent
              font.family: Style.font.menuFamily
              onAccepted: root.submitPin()
              Keys.forwardTo: root.pinClosed ? [overlayRoot] : []   // the field would keep some keys
            }

            // Shows as many dots as vesperd has digits.
            Binding {
              when: root.pinFromVesperd
              target: pinInput
              property: "text"
              value: "0".repeat(root.famService ? root.famService.pinBoxDigits : 0)
              restoreMode: Binding.RestoreNone
            }

            Txt {
              objectName: "keyboardBusy"
              visible: root.held && root.desk !== null && root.desk.keyboards && !root.typedHere && !root.pinFromVesperd
              width: parent.width
              text: strings.t("pin.keyboardBusy")
              wrapMode: Text.WordWrap
              color: root.surfaceUrgent
            }

            Txt {
              visible: !pinInput.visible && !root.pinWaits
              width: parent.width
              text: strings.t(!root.pinUnavailable ? "pin.starting" : root.famState.phoneCanApprove ? "pin.usePhone" : "pin.offline")
              wrapMode: Text.WordWrap
            }

            // vesperd goes by a key's place, which is wrong for a layout that moves the digits.
            Txt {
              visible: root.pinFromVesperd && root.pinFailures >= 2 && !root.pinUnavailable
              width: parent.width
              text: strings.t(root.famState.phoneCanApprove ? "request.phoneHint" : "pin.getOnline")
              wrapMode: Text.WordWrap
            }

            OverlayBtn {
              visible: pinInput.visible || root.pinWaits
              width: parent.width
              text: strings.t(root.pinWaits ? "pin.again" : "pin.submit")
              active: true
              enabled: !root.actionBusy
              onClicked: root.submitPin()
            }
          }

          // Feedback line
          Txt {
            visible: root.feedbackText !== "" && !(root.requestBlocked && !root.showPinForm && root.feedbackOk)
            width: parent.width
            text: root.feedbackText
            wrapMode: Text.WordWrap
            color: root.feedbackOk ? root.surfaceAccent : root.surfaceUrgent
          }

          // Bottom toggle & dismiss bar
          Row {
            visible: root.mode !== "pair_request"
            width: parent.width
            spacing: Style.space(8)

            OverlayBtn {
              width: (!root.enforced || root.famState.allowed) ? (parent.width - Style.space(8)) / 2 : parent.width
              text: root.showPinForm ? strings.t("request.section") : strings.t(root.famState.phoneCanApprove ? "pin.openInstead" : "pin.open")
              onClicked: {
                root.showPinForm = !root.showPinForm
                root.feedbackText = ""
                if (root.showPinForm) Qt.callLater(function() { pinInput.forceActiveFocus() })
              }
            }

            OverlayBtn {
              visible: !root.enforced || root.famState.allowed
              width: (parent.width - Style.space(8)) / 2
              text: strings.t("action.close")
              onClicked: root.dismiss()
            }
          }
        }
      }
    }
  }

  // Closes once it is drawn. That may take a while on a slow computer.
  property bool leaving: false
  Timer {
    objectName: "leavingTimer"
    interval: 10000
    running: root.leaving
    onTriggered: root.leaving = false
  }
  Ui.OverlayWindow {
    id: leavingWindow
    objectName: "leavingWindow"
    screen: overlayWindow.screen
    shown: root.leaving
    shownKeyboardFocus: WlrKeyboardFocus.Exclusive
    Component.onCompleted: WlrLayershell.namespace = "dev-deusvult-vesper-leaving"

    Item {
      id: leavingRoot
      anchors.fill: parent
      Connections {
        target: leavingRoot.Window.window
        function onFrameSwapped() { root.leaving = false }
      }
    }
  }

  component Txt: Text {
    textFormat: Text.PlainText
    color: root.surfaceForeground
    font.family: Style.font.menuFamily
    font.pixelSize: Style.font.bodySmall
  }

  component OverlayBtn: Ui.Button {
    bordered: true
    focusable: true
    foreground: root.surfaceForeground
    accent: root.surfaceAccent
    fontFamily: Style.font.menuFamily
    opacity: enabled ? 1.0 : 0.5
  }
}
