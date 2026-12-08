pragma ComponentBehavior: Bound
import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui as Ui
import "lib/Model.js" as Model

// Bar widget + keyboard-navigable popout for dev.deusvult.vesper.
//
//   bar    shield glyph + remaining time (icon-only on vertical bars)
//   left   popout with screen-time progress, quick time requests, and Parent Unlock
//   right  refresh status immediately
Ui.Panel {
  id: root
  moduleName: "dev.deusvult.vesper"
  manageIpc: false

  readonly property string pluginId: "dev.deusvult.vesper"
  readonly property bool showRemainingText: setting("showRemainingText", true) !== false
  readonly property bool hideWhenUnmanaged: setting("hideWhenUnmanaged", true) !== false

  readonly property var famService: {
    var sh = root.bar ? root.bar.shell : null
    if (!sh) return null
    var map = sh.services
    if (typeof sh.serviceFor === "function") return sh.serviceFor(root.pluginId)
    return map ? (map[root.pluginId] || null) : null
  }

  readonly property var famState: famService && famService.familyState ? famService.familyState : Model.defaultState()
  readonly property var setupState: famService && famService.setupState ? famService.setupState : Model.defaultSetupState()
  readonly property bool shouldShowButton: !hideWhenUnmanaged || famState.isAdmin || !famState.daemonReachable || famState.managed || famState.pendingRequests > 0
  readonly property string shieldGlyph: "\u{F0498}"
  readonly property bool remoteViewing: famState.daemonReachable && famState.remoteViewing === true
  readonly property string remoteGuardianName: famState.remoteGuardianName && famState.remoteGuardianName !== ""
    ? famState.remoteGuardianName : "Guardian"
  readonly property bool focusActive: famState.daemonReachable && famState.managed && famState.focusActive === true
  readonly property string remainingLabel: famState.daemonReachable && famState.managed
    ? (!famState.allowed ? "0m" : (famState.remainingSecs >= 0 ? Model.formatDurationCompact(famState.remainingSecs) : ""))
    : ""
  readonly property string barLabel: remoteViewing
    ? strings.t("remote.viewingShort").arg(remoteGuardianName)
    : (focusActive ? strings.t("focus.short") : remainingLabel)
  readonly property bool isUrgent: Model.isUrgentState(famState)
  readonly property bool isWarning: Model.isWarningState(famState)
  readonly property real progress: Model.progressFraction(famState.activeSecsToday, famState.dailyLimitSecs, famState.bonusSecsToday)

  property string localFeedback: ""

  function syncServiceSettings() {
    if (!famService || typeof famService.configure !== "function") return
    famService.configure(
      setting("command", "vesperctl"),
      setting("socketPath", "/run/vesper/ctl.sock"),
      setting("showNotifications", true),
      setting("refreshSeconds", 30)
    )
  }

  onFamServiceChanged: syncServiceSettings()
  onSettingsChanged: syncServiceSettings()
  Component.onCompleted: syncServiceSettings()

  Commons.Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  Connections {
    target: root.famService
    ignoreUnknownSignals: true
    function onRequestSent(ok, message) {
      root.localFeedback = Model.sanitizePlainText(message, 120)
    }
  }

  visible: shouldShowButton
  implicitWidth: shouldShowButton ? button.implicitWidth : 0
  implicitHeight: shouldShowButton ? button.implicitHeight : 0

  function triggerRequest(minutes) {
    if (!famService) {
      localFeedback = strings.t("status.offline")
      return
    }
    if (famState.isAdmin && !famState.callerIsChild && famState.username !== "") {
      var grantKind = (!famState.allowed && famState.lockReason === "outside_allowed_hours")
        ? "downtime-bypass" : "screen-time"
      famService.submitAdminGrant(famState.username, minutes, grantKind)
      return
    }
    var kind = (!famState.allowed && famState.lockReason === "outside_allowed_hours")
      ? "downtime-bypass" : "more-time"
    famService.submitTimeRequest(minutes, kind, "")
  }

  function openParentUnlock() {
    root.close()
    if (famService) {
      famService.summonOverlay({
        mode: "pin",
        reason: famState.lockReason,
        targetUser: famState.username,
        message: "",
        enforced: false
      })
    }
  }

  Ui.BarIconButton {
    id: button
    anchors.fill: parent
    visible: root.shouldShowButton
    bar: root.bar
    text: root.shieldGlyph
    labelText: root.showRemainingText && !vertical ? root.barLabel : ""
    slotSize: Style.bar.iconSlot * (root.showRemainingText && !vertical && root.barLabel !== "" ? (root.remoteViewing ? 4.2 : 2.8) : 1)
    active: root.isUrgent || root.remoteViewing || root.focusActive || root.famState.pendingRequests > 0
    tooltipText: {
      if (root.opened) return ""
      if (!root.famState.daemonReachable) return Model.sanitizePlainText(strings.t("tooltip.offline"), 120)
      if (root.remoteViewing) {
        return Model.sanitizePlainText(strings.t("remote.viewingTooltip").arg(root.remoteGuardianName), 120)
      }
      if (root.focusActive) {
        var r = root.famState.focusReason !== "" ? root.famState.focusReason : strings.t("focus.defaultReason")
        return Model.sanitizePlainText(strings.t("focus.tooltip").arg(r), 120)
      }
      if (!root.famState.managed) {
        if (root.famState.pendingRequests > 0) {
          return Model.sanitizePlainText(
            strings.tn("status.pendingRequests", root.famState.pendingRequests)
              .arg(Commons.I18n.formatNumber(root.famState.pendingRequests)),
            120
          )
        }
        return Model.sanitizePlainText(strings.t("status.unmanaged"), 120)
      }
      if (!root.famState.allowed) return Model.sanitizePlainText(strings.t("tooltip.locked"), 120)
      var label = root.remainingLabel !== "" ? root.remainingLabel : strings.t("status.unlimited")
      return Model.sanitizePlainText(strings.t("tooltip.active").arg(label), 120)
    }
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.RightButton) {
        if (root.famService) {
          root.famService.refresh()
          if (root.famState.isAdmin) root.famService.refreshSetup()
        }
      } else if (mouseButton === Qt.MiddleButton && root.famState.isAdmin) {
        if (root.famService) root.famService.openDashboard()
      } else {
        root.localFeedback = ""
        if (root.famService && root.famState.isAdmin) root.famService.refreshSetup()
        root.toggle()
      }
    }
  }

  Ui.KeyboardPanel {
    id: panel
    anchorItem: button
    owner: root
    bar: root.bar
    open: root.opened
    focusTarget: keyCatcher
    contentWidth: panel.fittedContentWidth(Style.space(320))
    contentHeight: panel.fittedContentHeight(column.implicitHeight)

    Ui.PanelKeyCatcher {
      id: keyCatcher
      anchors.fill: parent
      onCloseRequested: root.close()
      onTabRequested: function(direction) { root.switchPanel(direction) }

      Column {
        id: column
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: parent.top
        spacing: Style.space(12)

        // Hero: shield glyph + title/account + remaining readout
        Item {
          width: parent.width
          implicitHeight: Math.max(heroIcon.implicitHeight, heroLabels.implicitHeight)

          Text {
            id: heroIcon
            textFormat: Text.PlainText
            text: root.shieldGlyph
            color: root.isUrgent ? (root.bar ? root.bar.urgent : Commons.Color.accent) : root.barForeground
            font.family: root.bar ? root.bar.fontFamily : Style.font.family
            font.pixelSize: Style.font.display
            anchors.left: parent.left
            anchors.verticalCenter: parent.verticalCenter
          }

          Column {
            id: heroLabels
            anchors.left: heroIcon.right
            anchors.leftMargin: Style.space(10)
            anchors.right: heroRemaining.left
            anchors.verticalCenter: parent.verticalCenter
            spacing: Style.space(2)

            Text {
              width: parent.width
              textFormat: Text.PlainText
              text: root.famState.displayName !== "" ? root.famState.displayName : strings.t("app.title")
              elide: Text.ElideRight
              color: root.barForeground
              font.family: root.bar ? root.bar.fontFamily : Style.font.family
              font.pixelSize: Style.font.title
              font.bold: true
            }

            Text {
              width: parent.width
              textFormat: Text.PlainText
              text: {
                if (!root.famState.daemonReachable) return strings.t("status.offline")
                if (!root.famState.managed) {
                  if (root.famState.isAdmin) {
                    if (root.setupState.loaded && !root.setupState.ownerClaimed) return strings.t("admin.onboardingReady")
                    if (root.setupState.ownerClaimed) return strings.t("admin.ownerSubtitle").arg(root.setupState.ownerDisplayName)
                    return strings.t("admin.section")
                  }
                  return strings.t("status.unmanaged")
                }
                if (!root.famState.allowed) {
                  if (root.famState.lockReason === "outside_allowed_hours") return strings.t("lock.downtime")
                  if (root.famState.lockReason === "manual_lock") return strings.t("lock.manual")
                  return strings.t("lock.dailyLimit")
                }
                return root.remainingLabel !== ""
                  ? strings.t("status.remaining").arg(root.remainingLabel)
                  : strings.t("status.unlimited")
              }
              wrapMode: Text.WordWrap
              color: root.barForeground
              opacity: 0.72
              font.family: root.bar ? root.bar.fontFamily : Style.font.family
              font.pixelSize: Style.font.bodySmall
            }
          }

          Text {
            id: heroRemaining
            visible: root.famState.daemonReachable && root.famState.managed && root.remainingLabel !== ""
            textFormat: Text.PlainText
            text: root.remainingLabel
            color: root.isUrgent ? (root.bar ? root.bar.urgent : Commons.Color.accent) : root.barForeground
            font.family: root.bar ? root.bar.fontFamily : Style.font.family
            font.pixelSize: Style.font.title
            font.bold: true
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
          }
        }

        // Visible banner while a guardian is actively viewing via Gliff
        Rectangle {
          visible: root.remoteViewing
          width: parent.width
          implicitHeight: remoteViewingLabel.implicitHeight + Style.space(12)
          radius: Style.cornerRadius
          color: Qt.alpha(Commons.Color.accent, 0.18)
          border.width: 1
          border.color: Qt.alpha(Commons.Color.accent, 0.55)

          Text {
            id: remoteViewingLabel
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.margins: Style.space(8)
            textFormat: Text.PlainText
            text: strings.t("remote.viewingBanner").arg(root.remoteGuardianName)
            wrapMode: Text.WordWrap
            color: root.barForeground
            font.family: root.bar ? root.bar.fontFamily : Style.font.family
            font.pixelSize: Style.font.bodySmall
            font.bold: true
          }
        }

        // Visible banner while Homework / Focus Mode is active
        Rectangle {
          visible: root.focusActive
          width: parent.width
          implicitHeight: focusBannerLabel.implicitHeight + Style.space(12)
          radius: Style.cornerRadius
          color: Qt.alpha(Commons.Color.accent, 0.14)
          border.width: 1
          border.color: Qt.alpha(Commons.Color.accent, 0.45)

          Text {
            id: focusBannerLabel
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.margins: Style.space(8)
            textFormat: Text.PlainText
            text: {
              var reason = root.famState.focusReason !== "" ? root.famState.focusReason : strings.t("focus.defaultReason")
              return root.famState.focusPauseBudget
                ? strings.t("focus.bannerPaused").arg(reason)
                : strings.t("focus.banner").arg(reason)
            }
            wrapMode: Text.WordWrap
            color: root.barForeground
            font.family: root.bar ? root.bar.fontFamily : Style.font.family
            font.pixelSize: Style.font.bodySmall
            font.bold: true
          }
        }

        // Daily screen-time progress bar
        Rectangle {
          visible: root.famState.daemonReachable && root.famState.managed && root.famState.dailyLimitSecs > 0
          width: parent.width
          height: Style.space(6)
          radius: Math.min(Style.space(3), Style.cornerRadius)
          color: Qt.alpha(root.barForeground, 0.16)

          Rectangle {
            width: Math.max(0, Math.min(parent.width, parent.width * root.progress))
            height: parent.height
            radius: parent.radius
            color: root.isUrgent ? (root.bar ? root.bar.urgent : Commons.Color.accent) : Commons.Color.accent
            Behavior on width {
              NumberAnimation {
                duration: Style.duration(180)
                easing.type: Easing.OutCubic
              }
            }
          }
        }

        // Usage breakdown rows
        Column {
          visible: root.famState.daemonReachable && root.famState.managed
          width: parent.width
          spacing: Style.space(4)

          InfoRow {
            label: strings.t("status.used")
            value: Model.formatDurationCompact(root.famState.activeSecsToday) || "0m"
          }
          InfoRow {
            visible: root.famState.dailyLimitSecs > 0
            label: strings.t("status.budget")
            value: Model.formatDurationCompact(root.famState.dailyLimitSecs)
          }
          InfoRow {
            visible: root.famState.bonusSecsToday > 0
            label: strings.t("status.bonus")
            value: "+" + Model.formatDurationCompact(root.famState.bonusSecsToday)
          }
          InfoRow {
            visible: root.famState.nextAllowed !== ""
            label: strings.t("status.nextAllowed")
            value: root.famState.nextAllowed
          }
        }

        // Top apps used today
        Column {
          visible: root.famState.daemonReachable && root.famState.managed && root.famState.appUsageToday.length > 0
          width: parent.width
          spacing: Style.space(4)

          Ui.PanelSectionHeader {
            text: strings.t("status.topApps")
            foreground: root.barForeground
            fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
          }

          Repeater {
            model: root.famState.appUsageToday.slice(0, 3)
            delegate: InfoRow {
              required property var modelData
              label: modelData.appLabel
              value: Model.formatDurationCompact(modelData.activeSecs) || "0m"
            }
          }
        }

        Ui.PanelSeparator {
          visible: root.famState.daemonReachable && root.famState.managed
          foreground: root.barForeground
        }

        // Quick "Ask for more time" actions
        Column {
          visible: root.famState.daemonReachable && root.famState.managed
          width: parent.width
          spacing: Style.space(8)

          Ui.PanelSectionHeader {
            text: (root.famState.isAdmin && !root.famState.callerIsChild)
              ? strings.t("grant.section") : strings.t("request.section")
            foreground: root.barForeground
            fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
          }

          Row {
            width: parent.width
            spacing: Style.space(6)

            Ui.Button {
              width: (parent.width - Style.space(12)) / 3
              text: "+15m"
              bordered: true
              focusable: true
              enabled: !root.famService || !root.famService.actionBusy
              foreground: root.barForeground
              fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
              onClicked: root.triggerRequest(15)
            }
            Ui.Button {
              width: (parent.width - Style.space(12)) / 3
              text: "+30m"
              bordered: true
              focusable: true
              enabled: !root.famService || !root.famService.actionBusy
              foreground: root.barForeground
              fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
              onClicked: root.triggerRequest(30)
            }
            Ui.Button {
              width: (parent.width - Style.space(12)) / 3
              text: "+1h"
              bordered: true
              focusable: true
              enabled: !root.famService || !root.famService.actionBusy
              foreground: root.barForeground
              fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
              onClicked: root.triggerRequest(60)
            }
          }

          Text {
            visible: root.localFeedback !== ""
            width: parent.width
            textFormat: Text.PlainText
            text: root.localFeedback
            wrapMode: Text.WordWrap
            color: root.barForeground
            opacity: 0.78
            font.family: root.bar ? root.bar.fontFamily : Style.font.family
            font.pixelSize: Style.font.bodySmall
          }
        }

        // Parent console & 1-click Tailscale setup (shown on admin sessions)
        Column {
          visible: root.famState.daemonReachable && root.famState.isAdmin
          width: parent.width
          spacing: Style.space(8)

          Ui.PanelSeparator {
            foreground: root.barForeground
          }

          Ui.PanelSectionHeader {
            text: (root.setupState.loaded && !root.setupState.ownerClaimed)
              ? strings.t("admin.onboardingTitle") : strings.t("admin.section")
            foreground: root.barForeground
            fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
          }

          Text {
            visible: root.setupState.loaded && !root.setupState.ownerClaimed
            width: parent.width
            textFormat: Text.PlainText
            text: strings.t("admin.onboardingHint")
            wrapMode: Text.WordWrap
            color: root.barForeground
            opacity: 0.76
            font.family: root.bar ? root.bar.fontFamily : Style.font.family
            font.pixelSize: Style.font.bodySmall
          }

          Ui.Button {
            visible: root.setupState.loaded && !root.setupState.ownerClaimed
            width: parent.width
            text: (root.famService && root.famService.setupBusy)
              ? strings.t("admin.settingUp")
              : strings.t("admin.claimOwner")
            bordered: true
            focusable: true
            enabled: !root.famService || !root.famService.setupBusy
            foreground: root.barForeground
            fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
            onClicked: {
              if (root.famService) {
                root.famService.claimOwnerAndSetup(root.setupState.tailscaleRunning, 8443)
              }
            }
          }

          Rectangle {
            visible: root.setupState.loaded && !root.setupState.ownerClaimed && root.setupState.pairEligible && root.setupState.pairCode !== ""
            width: parent.width
            implicitHeight: pairCodeCol.implicitHeight + Style.space(12)
            radius: Style.cornerRadius
            color: Qt.alpha(Commons.Color.accent, 0.12)
            border.width: 1
            border.color: Qt.alpha(Commons.Color.accent, 0.4)

            Column {
              id: pairCodeCol
              anchors.left: parent.left
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              anchors.margins: Style.space(8)
              spacing: Style.space(2)

              Text {
                width: parent.width
                textFormat: Text.PlainText
                text: strings.t("admin.pairCodeTitle")
                color: root.barForeground
                opacity: 0.78
                font.family: root.bar ? root.bar.fontFamily : Style.font.family
                font.pixelSize: Style.font.bodySmall
              }

              Text {
                width: parent.width
                textFormat: Text.PlainText
                text: root.setupState.pairCode
                color: root.barForeground
                font.family: root.bar ? root.bar.fontFamily : Style.font.family
                font.pixelSize: Style.font.title
                font.bold: true
              }

              Text {
                width: parent.width
                textFormat: Text.PlainText
                text: strings.t("admin.pairCodeHint")
                wrapMode: Text.WordWrap
                color: root.barForeground
                opacity: 0.72
                font.family: root.bar ? root.bar.fontFamily : Style.font.family
                font.pixelSize: Style.font.bodySmall
              }
            }
          }

          InfoRow {
            visible: root.setupState.loaded && root.setupState.ownerClaimed
            label: strings.t("admin.owner")
            value: root.setupState.ownerDisplayName
          }

          InfoRow {
            visible: root.setupState.loaded
            label: strings.t("admin.tailscale")
            value: root.setupState.serveActive
              ? (":" + root.setupState.servePort)
              : (root.setupState.tailscaleRunning ? strings.t("admin.notExposed") : strings.t("admin.offline"))
          }

          InfoRow {
            visible: root.setupState.loaded
            label: strings.t("admin.pin")
            value: root.setupState.pinConfigured ? strings.t("admin.ready") : strings.t("admin.notSet")
          }

          InfoRow {
            visible: root.setupState.loaded && root.setupState.ownerClaimed
            label: strings.t("admin.children")
            value: String(root.setupState.childCount)
          }

          Ui.Button {
            visible: root.setupState.loaded
            width: parent.width
            text: strings.t("admin.openDashboard")
            bordered: true
            focusable: true
            foreground: root.barForeground
            fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
            onClicked: {
              if (root.famService && root.famService.openDashboard()) {
                root.close()
              }
            }
          }

          Row {
            visible: root.setupState.loaded && root.setupState.childCount > 0
            width: parent.width
            spacing: Style.space(8)

            Ui.Button {
              width: (parent.width - Style.space(8)) / 2
              text: strings.t("admin.pauseDinner")
              bordered: true
              focusable: true
              enabled: !root.famService || !root.famService.actionBusy
              foreground: root.barForeground
              fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
              onClicked: {
                if (root.famService) root.famService.pauseFamily(60, "Dinner")
              }
            }

            Ui.Button {
              width: (parent.width - Style.space(8)) / 2
              text: strings.t("admin.resumeAll")
              bordered: true
              focusable: true
              enabled: !root.famService || !root.famService.actionBusy
              foreground: root.barForeground
              fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
              onClicked: {
                if (root.famService) root.famService.resumeFamily()
              }
            }
          }

          Ui.Button {
            visible: root.setupState.loaded && root.setupState.ownerClaimed && !root.setupState.serveActive && root.setupState.tailscaleInstalled
            width: parent.width
            text: (root.famService && root.famService.setupBusy)
              ? strings.t("admin.enablingTailscale")
              : strings.t("admin.enableTailscale")
            bordered: true
            focusable: true
            enabled: !root.famService || !root.famService.setupBusy
            foreground: root.barForeground
            fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
            onClicked: {
              if (root.famService) root.famService.enableTailscaleServe(8443)
            }
          }

          Text {
            visible: !root.famState.managed && root.localFeedback !== ""
            width: parent.width
            textFormat: Text.PlainText
            text: root.localFeedback
            wrapMode: Text.WordWrap
            color: root.barForeground
            opacity: 0.78
            font.family: root.bar ? root.bar.fontFamily : Style.font.family
            font.pixelSize: Style.font.bodySmall
          }
        }

        // Footer actions
        Row {
          width: parent.width
          spacing: Style.space(8)

          Ui.Button {
            visible: root.famState.daemonReachable && root.famState.managed
            width: (parent.width - Style.space(8)) / 2
            text: strings.t("pin.open")
            bordered: true
            focusable: true
            foreground: root.barForeground
            fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
            onClicked: root.openParentUnlock()
          }

          Ui.Button {
            width: (root.famState.daemonReachable && root.famState.managed) ? (parent.width - Style.space(8)) / 2 : parent.width
            text: strings.t("action.refresh")
            bordered: true
            focusable: true
            foreground: root.barForeground
            fontFamily: root.bar ? root.bar.fontFamily : Style.font.family
            onClicked: {
              if (root.famService) {
                root.famService.refresh()
                if (root.famState.isAdmin) root.famService.refreshSetup()
              }
            }
          }
        }
      }
    }
  }

  component InfoRow: Item {
    property string label: ""
    property string value: ""
    width: parent ? parent.width : 0
    implicitHeight: Math.max(leftLabel.implicitHeight, rightValue.implicitHeight)

    Text {
      id: leftLabel
      textFormat: Text.PlainText
      text: parent.label
      color: root.barForeground
      opacity: 0.65
      font.family: root.bar ? root.bar.fontFamily : Style.font.family
      font.pixelSize: Style.font.bodySmall
      anchors.left: parent.left
    }

    Text {
      id: rightValue
      textFormat: Text.PlainText
      text: parent.value
      color: root.barForeground
      font.family: root.bar ? root.bar.fontFamily : Style.font.family
      font.pixelSize: Style.font.bodySmall
      anchors.right: parent.right
    }
  }
}
