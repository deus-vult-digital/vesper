pragma ComponentBehavior: Bound
import QtQuick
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
  readonly property color surfaceBackground: Commons.Color.menu.background
  readonly property color surfaceForeground: Commons.Color.menu.text
  readonly property color surfaceScrim: Commons.Color.menu.scrim
  readonly property color surfaceAccent: Commons.Color.accent
  readonly property color surfaceUrgent: Commons.Color.urgent
  readonly property var famService: {
    if (!root.shell) return null
    var map = root.shell.services
    if (typeof root.shell.serviceFor === "function") return root.shell.serviceFor(root.pluginId)
    return map ? (map[root.pluginId] || null) : null
  }
  readonly property var famState: famService && famService.familyState ? famService.familyState : Model.defaultState()
  readonly property bool requestBlocked: Model.isRequestBlocked(famState)
  readonly property string requestBlockedHint: Model.requestBlockHint(famState, strings)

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
  readonly property bool lockOnScreen: held && overlayWindow.contentRevealed
  onLockOnScreenChanged: if (famService && typeof famService.setLockScreenShowing === "function") famService.setLockScreenShowing(lockOnScreen)
  Component.onDestruction: if (famService && typeof famService.setLockScreenShowing === "function") famService.setLockScreenShowing(false)
  property int graceRemaining: 0
  property bool logsOut: false
  property int selectedMinutes: 30
  property bool showPinForm: false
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
    if (opened && enforced && (!payload.enforced || payload.onlyIfClosed)) return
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
    showPinForm = (payload.mode === "pin")
    selectedMinutes = 30
    feedbackText = ""
    feedbackOk = false
    waitingApproval = false
    pinInput.text = ""
    noteInput.text = ""
    opened = true

    if (graceRemaining > 0) graceTimer.restart()
    else graceTimer.stop()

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

  function submitRequest() {
    if (!famService) {
      feedbackOk = false
      feedbackText = strings.t("status.offline")
      return
    }
    if (root.requestBlocked) {
      feedbackOk = false
      feedbackText = root.requestBlockedHint
      return
    }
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
    var candidate = pinInput.text
    pinInput.text = ""
    if (!Model.validatePinInput(candidate)) {
      feedbackOk = false
      feedbackText = strings.t("pin.invalid")
      return
    }
    if (!famService) {
      feedbackOk = false
      feedbackText = strings.t("status.offline")
      return
    }
    var target = appKey !== "" ? appKey : ""
    famService.submitPinUnlock(candidate, selectedMinutes, targetUser, target)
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
    function onPinUnlockFinished(ok, msg) {
      root.feedbackOk = ok
      root.feedbackText = Model.sanitizePlainText(msg, 140)
      if (ok) {
        root.enforced = false
        root.close()
      }
    }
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

  Ui.OverlayWindow {
    id: overlayWindow
    objectName: "overlayWindow"
    shown: root.opened
    shownLayer: WlrLayer.Overlay
    shownKeyboardFocus: root.opened ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None
    // Assigned here because the QML test stubs can't declare attached properties. The first open comes later.
    Component.onCompleted: WlrLayershell.namespace = "dev-deusvult-vesper"

    Item {
      id: overlayRoot
      anchors.fill: parent
      focus: root.opened

      Keys.onEscapePressed: root.dismiss()

      // Fullscreen backdrop; clicking outside dismisses only when not hard-enforced. The lock screen's is solid
      // in every theme, so nothing behind it can be watched.
      Rectangle {
        objectName: "backdrop"
        anchors.fill: parent
        color: root.enforced ? Qt.alpha(root.surfaceBackground, 1) : root.surfaceScrim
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

              Text {
                anchors.centerIn: parent
                textFormat: Text.PlainText
                text: "\u{F0498}"
                color: root.surfaceAccent
                font.family: Style.font.menuFamily
                font.pixelSize: Style.font.title
              }
            }

            Column {
              width: root.mode === "pair_request" ? (parent.width - Style.space(54)) : parent.width
              spacing: Style.space(4)

              Text {
                visible: root.mode === "pair_request"
                width: parent.width
                textFormat: Text.PlainText
                text: strings.t("admin.pairEyebrow")
                color: root.surfaceAccent
                font.family: Style.font.menuFamily
                font.pixelSize: Style.font.bodySmall
                font.bold: true
                font.letterSpacing: Style.space(1)
              }

              Text {
                width: parent.width
                textFormat: Text.PlainText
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
                color: root.surfaceForeground
                font.family: Style.font.menuFamily
                font.pixelSize: Style.font.title
                font.bold: true
              }

              Text {
                visible: root.mode === "pair_request" || root.message !== "" || root.graceRemaining > 0
                width: parent.width
                textFormat: Text.PlainText
                text: root.mode === "pair_request"
                  ? strings.t("admin.pairCodeHint")
                  : (root.graceRemaining > 0
                    ? (root.message !== "" ? root.message + " — " : "") + strings.t(root.logsOut ? "lock.graceLogout" : "lock.grace").arg(Commons.I18n.formatNumber(root.graceRemaining))
                    : root.message)
                wrapMode: Text.WordWrap
                color: root.surfaceForeground
                opacity: 0.72
                font.family: Style.font.menuFamily
                font.pixelSize: Style.font.bodySmall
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

                Text {
                  width: parent.width
                  textFormat: Text.PlainText
                  horizontalAlignment: Text.AlignHCenter
                  text: strings.t("admin.pairCodeLabel")
                  color: root.surfaceForeground
                  opacity: 0.68
                  font.family: Style.font.menuFamily
                  font.pixelSize: Style.font.bodySmall
                  font.bold: true
                  font.letterSpacing: Style.space(1)
                }

                Text {
                  width: parent.width
                  textFormat: Text.PlainText
                  horizontalAlignment: Text.AlignHCenter
                  text: root.pairCode
                  color: root.surfaceForeground
                  font.family: Style.font.menuFamily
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
                enabled: !root.famService || !root.famService.actionBusy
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
                enabled: !root.famService || !root.famService.actionBusy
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
                enabled: root.showPinForm || (!root.waitingApproval && !root.requestBlocked && (!root.famService || !root.famService.actionBusy))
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

              Text {
                id: blockHintText
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.margins: Style.space(8)
                textFormat: Text.PlainText
                wrapMode: Text.WordWrap
                text: root.requestBlockedHint
                color: root.surfaceForeground
                font.family: Style.font.menuFamily
                font.pixelSize: Style.font.bodySmall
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
              enabled: !root.waitingApproval && !root.requestBlocked && (!root.famService || !root.famService.actionBusy)
              opacity: enabled ? 1.0 : 0.55
              onAccepted: root.submitRequest()
            }

            OverlayBtn {
              width: parent.width
              text: strings.t("request.send")
              active: true
              enabled: !root.waitingApproval && !root.requestBlocked && (!root.famService || !root.famService.actionBusy)
              onClicked: root.submitRequest()
            }
          }

          // Parent PIN section (submitted via stdin, never argv)
          Column {
            visible: root.mode !== "pair_request" && root.showPinForm
            width: parent.width
            spacing: Style.space(8)

            Ui.TextField {
              id: pinInput
              width: parent.width
              password: true
              maximumLength: 32
              placeholderText: strings.t("pin.placeholder")
              foreground: root.surfaceForeground
              accent: root.surfaceAccent
              font.family: Style.font.menuFamily
              onAccepted: root.submitPin()
            }

            OverlayBtn {
              width: parent.width
              text: strings.t("pin.submit")
              active: true
              enabled: !root.famService || !root.famService.actionBusy
              onClicked: root.submitPin()
            }
          }

          // Feedback line
          Text {
            visible: root.feedbackText !== "" && !(root.requestBlocked && !root.showPinForm && root.feedbackOk)
            width: parent.width
            textFormat: Text.PlainText
            text: root.feedbackText
            wrapMode: Text.WordWrap
            color: root.feedbackOk ? root.surfaceAccent : root.surfaceUrgent
            font.family: Style.font.menuFamily
            font.pixelSize: Style.font.bodySmall
          }

          // Bottom toggle & dismiss bar
          Row {
            visible: root.mode !== "pair_request"
            width: parent.width
            spacing: Style.space(8)

            OverlayBtn {
              width: (!root.enforced || root.famState.allowed) ? (parent.width - Style.space(8)) / 2 : parent.width
              text: root.showPinForm ? strings.t("request.section") : strings.t("pin.open")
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

  component OverlayBtn: Ui.Button {
    bordered: true
    focusable: true
    foreground: root.surfaceForeground
    accent: root.surfaceAccent
    fontFamily: Style.font.menuFamily
    opacity: enabled ? 1.0 : 0.5
  }
}
