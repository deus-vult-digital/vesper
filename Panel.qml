pragma ComponentBehavior: Bound
import QtQuick
import Quickshell.Hyprland
import qs.Commons
import qs.Commons as Commons
import qs.Ui as Ui
import "lib/Model.js" as Model

// Bar widget + keyboard-navigable popout for dev.deusvult.vesper.
Ui.Panel {
  id: root
  moduleName: "dev.deusvult.vesper"
  manageIpc: false

  readonly property string pluginId: "dev.deusvult.vesper"
  readonly property bool showRemainingText: setting("showRemainingText", true) !== false
  readonly property bool hideWhenUnmanaged: setting("hideWhenUnmanaged", true) !== false
  readonly property string uiFont: root.bar ? root.bar.fontFamily : Style.font.family
  // Popout cards paint Commons.Color.popups.background, so popout content must
  // use popup surface tokens — never root.barForeground, which adapts to
  // wallpaper luminance when the bar is transparent.
  readonly property color panelForeground: Commons.Color.popups.text
  readonly property color panelAccent: Commons.Color.accent
  readonly property color panelUrgent: Commons.Color.urgent
  readonly property color panelWarning: Commons.Color.warning

  readonly property var famService: {
    var sh = root.bar ? root.bar.shell : null
    if (!sh) return null
    if (typeof sh.serviceFor === "function") return sh.serviceFor(root.pluginId)
    return sh.services ? (sh.services[root.pluginId] || null) : null
  }

  readonly property var famState: famService && famService.familyState ? famService.familyState : Model.defaultState()
  readonly property var setupState: famService && famService.setupState ? famService.setupState : Model.defaultSetupState()
  readonly property string pluginVersion: famService && famService.pluginVersion ? String(famService.pluginVersion) : ""
  readonly property string daemonVersion: famService && famService.daemonVersion ? String(famService.daemonVersion) : ""
  readonly property string footerVersionLabel: {
    if (pluginVersion === "") return ""
    if (daemonVersion !== "" && daemonVersion !== pluginVersion) {
      var peerLabel = famState.remoteHub ? "Hub" : "daemon"
      return strings.t("app.title") + " v" + pluginVersion + " · " + peerLabel + " v" + daemonVersion
    }
    return strings.t("app.title") + " v" + pluginVersion
  }
  readonly property bool isParentView: Model.isParentView(famState)
  readonly property bool isKidView: famState.managed && !isParentView
  readonly property var updateSummary: (isParentView && famService && famService.updateSummary) ? famService.updateSummary : Model.emptyUpdateSummary()
  readonly property bool hasUpstreamUpdate: isParentView && famService !== null && famService.upstreamUpdateAvailable === true
  readonly property bool hasActionableUpdate: isParentView && famService !== null && famService.upstreamUpdateActionable === true
  readonly property bool needsShellReload: isParentView && famService !== null && famService.shellReloadRecommended === true
  readonly property bool shouldShowButton: !hideWhenUnmanaged || famState.isAdmin || !famState.daemonReachable || famState.managed || famState.pendingRequests > 0
  readonly property string shieldGlyph: "\u{F0498}"
  readonly property bool remoteViewing: famState.daemonReachable && famState.remoteViewing === true
  readonly property string remoteGuardianName: famState.remoteGuardianName || "Guardian"
  readonly property bool focusActive: famState.daemonReachable && famState.managed && famState.focusActive === true
  readonly property string remainingLabel: famState.daemonReachable && famState.managed
    ? (!famState.allowed ? "0m" : (famState.remainingSecs >= 0 ? Model.formatDurationCompact(famState.remainingSecs) : ""))
    : ""
  readonly property string barRemainingLabel: Model.kidBarRemainingLabel(famState)
  readonly property string barLabel: isParentView
    ? (famState.pendingRequests > 0 ? String(famState.pendingRequests) : ((hasActionableUpdate || needsShellReload) ? "\u2191" : ""))
    : (remoteViewing
      ? strings.t("remote.viewingShort").arg(remoteGuardianName)
      : (focusActive ? strings.t("focus.short") : barRemainingLabel))
  readonly property bool isUrgent: isParentView ? !famState.daemonReachable : Model.isUrgentState(famState)
  readonly property bool isWarning: isParentView ? false : Model.isWarningState(famState)
  readonly property real progress: Model.progressFraction(famState.activeSecsToday, famState.dailyLimitSecs, famState.bonusSecsToday)
  readonly property bool requestBlocked: isKidView && Model.isRequestBlocked(famState)
  readonly property string requestBlockedHint: {
    if (!requestBlocked) return ""
    const spec = Model.requestBlockHintSpec(famState)
    if (spec.key === "") return spec.fallback
    return spec.arg !== "" ? strings.t(spec.key).arg(spec.arg) : strings.t(spec.key)
  }
  readonly property var localAiState: famState && famState.localAi ? famState.localAi : Model.defaultLocalAi()
  readonly property bool showLocalAiSection: isKidView && famState.daemonReachable && famState.managed && famState.allowed && localAiState.enabled && localAiState.models.length > 0
  readonly property bool canSwitchAiHarness: famService !== null && famService.hasPiHarness === true && famService.hasOmpHarness === true
  property string selectedAiHarness: ""
  readonly property string effectiveAiHarness: {
    if (selectedAiHarness === "pi" || selectedAiHarness === "omp") return selectedAiHarness
    if (localAiState.preferredHarness === "pi" || localAiState.preferredHarness === "omp") return localAiState.preferredHarness
    if (famService && famService.hasPiHarness) return "pi"
    if (famService && famService.hasOmpHarness) return "omp"
    return "auto"
  }

  function kidSummaryStatus(kid) {
    if (!kid) return ""
    if (!kid.allowed) {
      if (kid.lockReason === "outside_allowed_hours") return strings.t("parent.statusDowntime")
      if (kid.lockReason === "manual_lock") return strings.t("parent.statusPaused")
      if (kid.lockReason === "disabled") return strings.t("parent.statusDisabled")
      return strings.t("parent.statusTimeUp")
    }
    if (kid.focusActive) return strings.t("parent.statusFocus")
    if (Model.isUnlimitedDaytime(kid)) {
      if (kid.limitedByWindow && kid.windowEndsAt !== "") {
        if (kid.remainingSecs >= 0 && kid.remainingSecs <= 3600) {
          return strings.t("parent.statusUntilBedtime").arg(Model.formatDurationCompact(kid.remainingSecs)).arg(kid.windowEndsAt)
        }
        return strings.t("parent.statusOpenUntilBedtime").arg(kid.windowEndsAt)
      }
      return strings.t("status.unlimited")
    }
    if (kid.remainingSecs >= 0) {
      const compact = Model.formatDurationCompact(kid.remainingSecs)
      if (kid.limitedByWindow && kid.windowEndsAt !== "") {
        return strings.t("parent.statusUntilBedtime").arg(compact).arg(kid.windowEndsAt)
      }
      return strings.t("status.remaining").arg(compact)
    }
    return strings.t("status.unlimited")
  }

  function appLimitStatusText(lim) {
    if (!lim) return ""
    if (!lim.allowedNow) {
      if (lim.action === "block") return strings.t("rules.blocked")
      if (lim.action === "limit" && lim.dailyLimitSecs > 0 && lim.usedSecsToday >= lim.dailyLimitSecs) {
        return strings.t("rules.limitReached")
      }
      return strings.t("rules.notNow")
    }
    if (lim.remainingSecs >= 0) {
      return strings.t("status.remaining").arg(Model.formatDurationCompact(lim.remainingSecs))
    }
    return strings.t("rules.allowed")
  }

  function requestSummary(req) {
    if (!req) return ""
    if (req.kind === "unlock_app" && req.target) {
      return strings.t("parent.requestUnlockAppMins").arg(Model.formatAppTarget(req.target, root.famState)).arg(req.requestedMins)
    }
    if (req.kind === "downtime_bypass") return strings.t("parent.requestDowntime").arg(req.requestedMins)
    return strings.t("parent.requestMoreTime").arg(req.requestedMins)
  }

  property string localFeedback: ""
  property bool showGamePicker: false
  onOpenedChanged: {
    if (!opened) showGamePicker = false
  }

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

  Commons.Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  Connections {
    target: root.famService
    ignoreUnknownSignals: true
    function onRequestSent(ok, message) {
      root.localFeedback = Model.sanitizePlainText(message, 200)
    }
    function onPanelCommand(action) {
      const target = root.panelCommandTarget()
      if (!target) return
      if (action === "close" || (action === "toggle" && target.opened)) target.close()
      else if (target.shouldShowButton) target.open()
    }
  }

  // Every monitor's bar has its own Panel and all of them hear a command. The first one picks who acts:
  // the open Panel, or else the one on the focused monitor.
  property string screenName: Screen.name
  function panelCommandTarget() {
    const live = bar && typeof bar.moduleWidgets === "function" ? bar.moduleWidgets(moduleName) : []
    const panels = live.length > 0 ? live : [root]
    if (panels[0] !== root) return null
    const focused = Hyprland.focusedMonitor ? Hyprland.focusedMonitor.name : ""
    return panels.find(p => p.opened) || panels.find(p => p.screenName === focused) || root
  }

  visible: shouldShowButton
  implicitWidth: shouldShowButton ? button.implicitWidth : 0
  implicitHeight: shouldShowButton ? button.implicitHeight : 0

  function triggerRequest(minutes) {
    if (!famService) { localFeedback = strings.t("status.offline"); return }
    var isDowntime = Model.generalRequestKind(famState) === "downtime-bypass"
    if (famState.isAdmin && !famState.callerIsChild && famState.username !== "") {
      famService.submitAdminGrant(famState.username, minutes, isDowntime ? "downtime-bypass" : "screen-time")
    } else {
      if (root.requestBlocked) {
        localFeedback = root.requestBlockedHint
        return
      }
      famService.submitTimeRequest(minutes, isDowntime ? "downtime-bypass" : "more-time", "")
    }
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

  function openAppRequest(lim) {
    if (!lim || !famService || root.requestBlocked) return
    var targetKey = Model.appLimitTargetKey(lim)
    if (!targetKey) return
    var label = lim.label || Model.formatAppTarget(targetKey, famState)
    root.close()
    famService.summonOverlay({
      mode: "request",
      appKey: targetKey,
      appLabel: label,
      targetUser: famState.username,
      message: lim.reason !== "" ? lim.reason : strings.t("request.appMessage").arg(label),
      enforced: false
    })
  }

  function openSpecificGameRequest(game) {
    if (!game || !famService || !game.appKey || root.requestBlocked) return
    var label = game.label || Model.formatAppTarget(game.appKey, famState)
    root.showGamePicker = false
    root.close()
    famService.summonOverlay({
      mode: "request",
      appKey: game.appKey,
      appLabel: label,
      targetUser: famState.username,
      message: strings.t("request.appMessage").arg(label),
      enforced: false
    })
  }

  function launchLocalAiModel(modelItem) {
    if (!modelItem || !famService || !root.localAiState.host || !modelItem.recipe) return
    var harness = root.effectiveAiHarness
    famService.launchLocalAi(root.localAiState.host, modelItem.recipe, harness)
    root.close()
  }

  Ui.BarIconButton {
    id: button
    anchors.fill: parent
    visible: root.shouldShowButton
    bar: root.bar
    text: root.shieldGlyph
    labelText: root.showRemainingText && !vertical ? root.barLabel : ""
    // Shells without labelExtent (4.6.0-rc1 and older) don't add the label's width themselves.
    slotSize: Style.bar.iconSlot * (button.labelExtent === undefined && labelText !== "" ? (root.remoteViewing && !root.isParentView ? 4.2 : (root.isParentView ? 2.0 : 2.8)) : 1)
    active: root.isParentView
      ? (Model.parentBarActive(
          root.famState,
          root.famService ? root.famService.loadedPluginVersion : "",
          root.famService ? root.famService.diskPluginVersion : ""
        ) || root.needsShellReload)
      : (root.isUrgent || root.remoteViewing || root.focusActive || root.famState.pendingRequests > 0)
    tooltipText: {
      if (root.opened) return ""
      if (!root.famState.daemonReachable) return Model.sanitizePlainText(strings.t("tooltip.offline"), 120)
      if (root.isParentView) {
        if (root.famState.pendingRequests > 0) {
          return Model.sanitizePlainText(
            strings.tn("status.pendingRequests", root.famState.pendingRequests).arg(Commons.I18n.formatNumber(root.famState.pendingRequests)),
            120
          )
        }
        if (root.needsShellReload) {
          return Model.sanitizePlainText(
            strings.t("tooltip.reloadShell").arg(root.famService ? (root.famService.targetReloadVersion || root.daemonVersion || root.pluginVersion) : root.pluginVersion),
            120
          )
        }
        if (root.hasUpstreamUpdate) {
          return Model.sanitizePlainText(
            (root.updateSummary && root.updateSummary.tooltipText !== "")
              ? root.updateSummary.tooltipText
              : strings.t("tooltip.updateAvailable").arg(root.famService ? root.famService.latestReleaseVersion : ""),
            120
          )
        }
        if (root.famState.activeCount > 0) {
          return Model.sanitizePlainText(strings.t("tooltip.parentAllGood").arg(Commons.I18n.formatNumber(root.famState.activeCount)), 120)
        }
        return Model.sanitizePlainText(strings.t("tooltip.parentIdle"), 120)
      }
      if (root.remoteViewing) return Model.sanitizePlainText(strings.t("remote.viewingTooltip").arg(root.remoteGuardianName), 120)
      if (root.focusActive) {
        return Model.sanitizePlainText(strings.t("focus.tooltip").arg(root.famState.focusReason || strings.t("focus.defaultReason")), 120)
      }
      if (!root.famState.managed) {
        if (root.famState.pendingRequests > 0) {
          return Model.sanitizePlainText(
            strings.tn("status.pendingRequests", root.famState.pendingRequests).arg(Commons.I18n.formatNumber(root.famState.pendingRequests)),
            120
          )
        }
        return Model.sanitizePlainText(strings.t("status.unmanaged"), 120)
      }
      if (!root.famState.allowed) return Model.sanitizePlainText(strings.t(root.famState.lockReason === "disabled" ? "lock.disabled" : "tooltip.locked"), 120)
      if (Model.isUnlimitedDaytime(root.famState)) {
        if (root.famState.limitedByWindow && root.famState.windowEndsAt !== "" && root.remainingLabel !== "") {
          return Model.sanitizePlainText(strings.t("tooltip.openUntilBedtime").arg(root.remainingLabel).arg(root.famState.windowEndsAt), 120)
        }
        return Model.sanitizePlainText(strings.t("tooltip.openUnlimited"), 120)
      }
      if (root.famState.limitedByWindow && root.famState.windowEndsAt !== "" && root.remainingLabel !== "") {
        return Model.sanitizePlainText(strings.t("tooltip.untilBedtime").arg(root.remainingLabel).arg(root.famState.windowEndsAt), 120)
      }
      return Model.sanitizePlainText(strings.t("tooltip.active").arg(root.remainingLabel || strings.t("status.unlimited")), 120)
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
    contentWidth: panel.fittedContentWidth(Style.space(340))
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
        spacing: Style.spacing.panelGap

        // Hero
        Item {
          width: parent.width
          implicitHeight: Math.max(heroIcon.implicitHeight, heroLabels.implicitHeight, heroRemaining.visible ? heroRemaining.implicitHeight : 0)

          Text {
            id: heroIcon
            textFormat: Text.PlainText
            text: root.shieldGlyph
            color: (root.isUrgent || (root.isParentView && root.famState.pendingRequests > 0))
              ? (root.isUrgent ? root.panelUrgent : root.panelAccent)
              : (root.isWarning ? root.panelWarning : root.panelForeground)
            font.family: root.uiFont
            font.pixelSize: Style.font.display
            anchors.left: parent.left
            anchors.verticalCenter: parent.verticalCenter
          }

          Column {
            id: heroLabels
            anchors.left: heroIcon.right
            anchors.leftMargin: typeof Style.heroTitleInset === "function" ? Style.heroTitleInset(heroIcon.width) : Style.space(12)
            anchors.right: heroRemaining.visible ? heroRemaining.left : parent.right
            anchors.rightMargin: heroRemaining.visible ? Style.space(8) : 0
            anchors.verticalCenter: parent.verticalCenter
            spacing: Style.space(2)

            Text {
              width: parent.width
              textFormat: Text.PlainText
              text: root.isParentView ? strings.t("app.title") : (root.famState.displayName || strings.t("app.title"))
              elide: Text.ElideRight
              color: root.panelForeground
              font.family: root.uiFont
              font.pixelSize: Style.font.title
              font.bold: true
            }

            Text {
              width: parent.width
              textFormat: Text.PlainText
              elide: Text.ElideRight
              color: root.isUrgent ? root.panelUrgent : root.panelForeground
              opacity: root.isUrgent ? 0.92 : 0.65
              font.family: root.uiFont
              font.pixelSize: Style.font.caption
              font.bold: true
              font.capitalization: Font.AllUppercase
              font.letterSpacing: 1.2
              text: {
                if (!root.famState.daemonReachable) return strings.t("status.offline")
                if (root.isParentView) {
                  if (root.famState.pendingRequests > 0) {
                    return strings.tn("status.pendingRequests", root.famState.pendingRequests).arg(Commons.I18n.formatNumber(root.famState.pendingRequests))
                  }
                  if (root.setupState.loaded && !root.setupState.ownerClaimed) return strings.t("admin.onboardingReady")
                  if (root.famState.activeCount > 0) return strings.t("parent.allGoodActive").arg(Commons.I18n.formatNumber(root.famState.activeCount))
                  if (root.famState.childCount > 0) return strings.t("parent.allGoodCount").arg(Commons.I18n.formatNumber(root.famState.childCount))
                  if (root.setupState.ownerClaimed) return strings.t("admin.ownerSubtitle").arg(root.setupState.ownerDisplayName)
                  return strings.t("admin.section")
                }
                if (!root.famState.managed) return strings.t("status.unmanaged")
                if (!root.famState.allowed) {
                  if (root.famState.lockReason === "outside_allowed_hours") return strings.t("lock.downtime")
                  if (root.famState.lockReason === "manual_lock") return strings.t("lock.manual")
                  if (root.famState.lockReason === "disabled") return strings.t("lock.disabled")
                  return strings.t("lock.dailyLimit")
                }
                if (root.isKidView) {
                  if (Model.isUnlimitedDaytime(root.famState)) {
                    if (root.famState.limitedByWindow && root.famState.windowEndsAt !== "") {
                      return strings.t("status.openUntilBedtime").arg(root.famState.windowEndsAt)
                    }
                    return strings.t("status.openNoCap")
                  }
                  if (root.famState.limitedByWindow && root.famState.windowEndsAt !== "" && root.remainingLabel !== "") {
                    return strings.t("status.untilBedtime").arg(root.famState.windowEndsAt)
                  }
                  return root.remainingLabel ? strings.t("status.timeLeftToday") : strings.t("status.unlimited")
                }
                return root.remainingLabel ? strings.t("status.remaining").arg(root.remainingLabel) : strings.t("status.unlimited")
              }
            }
          }

          Text {
            id: heroRemaining
            visible: root.isKidView && root.famState.daemonReachable && root.famState.managed && root.remainingLabel !== ""
            textFormat: Text.PlainText
            text: root.remainingLabel
            color: root.isUrgent ? root.panelUrgent : (root.isWarning ? root.panelWarning : root.panelForeground)
            font.family: root.uiFont
            font.pixelSize: Style.font.title
            font.bold: true
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
          }
        }

        // Reload suggestion when newer plugin files are already on disk waiting for a shell restart (parent view only)
        Rectangle {
          visible: root.isParentView && root.famService && root.famService.shellReloadRecommended
          width: parent.width
          implicitHeight: reloadCol.implicitHeight + Style.space(16)
          radius: Style.cornerRadius
          color: Qt.alpha(root.panelAccent, 0.12)
          border.width: Style.normalBorderWidth
          border.color: Qt.alpha(root.panelAccent, 0.45)

          Column {
            id: reloadCol
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.margins: Style.space(8)
            spacing: Style.space(6)

            BodyLabel {
              font.bold: true
              text: strings.t("update.reloadTitle").arg(root.famService ? (root.famService.targetReloadVersion || root.daemonVersion || root.pluginVersion) : root.pluginVersion)
            }

            BodyLabel {
              opacity: 0.78
              text: strings.t("update.reloadBody")
            }

            ActionBtn {
              width: parent.width
              active: true
              enabled: !root.famService || !root.famService.shellRestarting
              text: (root.famService && root.famService.shellRestarting) ? strings.t("update.reloading") : strings.t("update.reloadAction")
              onClicked: {
                if (root.famService) root.famService.restartOmarchyShell()
              }
            }
          }
        }

        // Diagnostic notice when vesperd is ahead of the plugin files on disk (parent view only)
        Rectangle {
          visible: root.isParentView && root.famService && root.famService.pluginFilesOutdated
          width: parent.width
          implicitHeight: outdatedCol.implicitHeight + Style.space(16)
          radius: Style.cornerRadius
          color: Qt.alpha(root.panelWarning, 0.12)
          border.width: Style.normalBorderWidth
          border.color: Qt.alpha(root.panelWarning, 0.45)

          Column {
            id: outdatedCol
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.margins: Style.space(8)
            spacing: Style.space(4)

            BodyLabel {
              font.bold: true
              text: strings.t("update.outdatedTitle").arg(root.pluginVersion).arg((root.famService && root.famService.localPeerVersion !== "") ? root.famService.localPeerVersion : root.daemonVersion)
            }

            BodyLabel {
              opacity: 0.78
              text: strings.t("update.outdatedBody")
            }
          }
        }

        // Upstream / fleet / local Vesper update notice (parent view only)
        Rectangle {
          objectName: "updateCard"
          visible: root.hasUpstreamUpdate
          width: parent.width
          implicitHeight: upstreamUpdateCol.implicitHeight + Style.space(16)
          radius: Style.cornerRadius
          color: root.hasActionableUpdate ? Qt.alpha(root.panelAccent, 0.12) : Qt.alpha(root.panelForeground, 0.06)
          border.width: Style.normalBorderWidth
          border.color: root.hasActionableUpdate ? Qt.alpha(root.panelAccent, 0.45) : Qt.alpha(root.panelForeground, 0.22)

          Column {
            id: upstreamUpdateCol
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.margins: Style.space(8)
            spacing: Style.space(6)

            BodyLabel {
              objectName: "updateCardTitle"
              font.bold: true
              text: (root.updateSummary && root.updateSummary.titleText !== "")
                ? root.updateSummary.titleText
                : strings.t("update.availableTitle").arg(root.famService ? root.famService.latestReleaseVersion : "")
            }

            BodyLabel {
              objectName: "updateCardSummary"
              opacity: 0.84
              text: (root.updateSummary && root.updateSummary.summaryLine !== "")
                ? root.updateSummary.summaryLine
                : strings.t("update.availableBody")
                    .arg(root.daemonVersion || root.pluginVersion)
                    .arg((root.famService && root.famService.latestReleaseSource !== "") ? root.famService.latestReleaseSource : "pkg.deusvult.dev")
            }

            BodyLabel {
              objectName: "updateCardDetail"
              visible: root.updateSummary && root.updateSummary.detailLine !== ""
              opacity: 0.68
              text: root.updateSummary ? root.updateSummary.detailLine : ""
            }

            Row {
              width: parent.width
              spacing: Style.space(6)

              ActionBtn {
                objectName: "updateNowBtn"
                visible: root.updateSummary && root.updateSummary.canUpdateNow === true
                width: (parent.width - Style.space(6)) / 2
                active: true
                enabled: !root.famService || (!root.famService.actionBusy && !root.famService.selfUpdating)
                text: (root.famService && root.famService.selfUpdating)
                  ? strings.t("update.installing")
                  : (root.updateSummary && root.updateSummary.updateCount > 1)
                  ? root.updateSummary.actionLabel
                  : strings.t("update.installAction")
                onClicked: {
                  if (root.famService) root.famService.updateNow()
                }
              }

              ActionBtn {
                objectName: "updateDetailsBtn"
                width: (root.updateSummary && root.updateSummary.canUpdateNow === true) ? (parent.width - Style.space(6)) / 2 : parent.width
                text: strings.t("update.openMaint")
                onClicked: {
                  if (root.famService && root.famService.openDashboard("settings/maint")) root.close()
                }
              }
            }
          }
        }

        // Gliff & Focus banners (kid view only)
        AccentBanner {
          visible: root.isKidView && root.remoteViewing
          text: strings.t("remote.viewingBanner").arg(root.remoteGuardianName)
        }
        AccentBanner {
          visible: root.isKidView && root.focusActive
          text: {
            var reason = root.famState.focusReason || strings.t("focus.defaultReason")
            return root.famState.focusPauseBudget ? strings.t("focus.bannerPaused").arg(reason) : strings.t("focus.banner").arg(reason)
          }
        }

        // Daily progress bar (kid view only — parents see calm household rows below)
        Rectangle {
          visible: root.isKidView && root.famState.daemonReachable && root.famState.managed && root.famState.dailyLimitSecs > 0
          width: parent.width
          height: Style.space(6)
          radius: Math.min(Style.space(3), Style.cornerRadius)
          color: Qt.alpha(root.panelForeground, 0.16)

          Rectangle {
            width: Math.max(0, Math.min(parent.width, parent.width * root.progress))
            height: parent.height
            radius: parent.radius
            color: root.isUrgent ? root.panelUrgent : (root.isWarning ? root.panelWarning : root.panelAccent)
            Behavior on width { NumberAnimation { duration: Style.duration(180); easing.type: Easing.OutCubic } }
          }
        }

        Ui.PanelSeparator {
          visible: root.isParentView && root.famState.daemonReachable && (root.famState.pendingRequestItems.length > 0 || root.famState.children.length > 0)
          foreground: root.panelForeground
        }

        // Pending time/app requests (parent view — Approve / Deny right from the bar)
        Column {
          visible: root.isParentView && root.famState.daemonReachable && root.famState.pendingRequestItems.length > 0
          width: parent.width
          spacing: Style.space(8)

          SectionHeader { text: strings.t("parent.requests") }
          Repeater {
            model: root.famState.pendingRequestItems
            delegate: Rectangle {
              id: reqCard
              required property var modelData
              width: parent.width
              implicitHeight: reqCol.implicitHeight + Style.space(16)
              radius: Style.cornerRadius
              color: Qt.alpha(root.panelAccent, 0.10)
              border.width: Style.normalBorderWidth
              border.color: Qt.alpha(root.panelAccent, 0.40)

              Column {
                id: reqCol
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.margins: Style.space(8)
                spacing: Style.space(6)

                Item {
                  width: parent.width
                  implicitHeight: Math.max(reqName.implicitHeight, reqAsk.implicitHeight)

                  Text {
                    id: reqName
                    textFormat: Text.PlainText
                    text: reqCard.modelData.displayName
                    elide: Text.ElideRight
                    color: root.panelForeground
                    font.family: root.uiFont
                    font.pixelSize: Style.font.bodySmall
                    font.bold: true
                    anchors.left: parent.left
                    anchors.right: reqAsk.left
                    anchors.rightMargin: Style.space(8)
                  }

                  Text {
                    id: reqAsk
                    textFormat: Text.PlainText
                    text: root.requestSummary(reqCard.modelData)
                    color: root.panelAccent
                    font.family: root.uiFont
                    font.pixelSize: Style.font.bodySmall
                    font.bold: true
                    anchors.right: parent.right
                  }
                }

                BodyLabel {
                  visible: reqCard.modelData.note !== ""
                  opacity: 0.78
                  text: "\u201C" + reqCard.modelData.note + "\u201D"
                }

                Row {
                  width: parent.width
                  spacing: Style.space(6)

                  ActionBtn {
                    width: (parent.width - Style.space(6)) / 2
                    text: strings.t("parent.approve")
                    active: true
                    enabled: !root.famService || !root.famService.actionBusy
                    onClicked: {
                      if (root.famService && root.famService.approveRequest(reqCard.modelData.id)) {
                        root.localFeedback = strings.t("parent.requestApproved").arg(reqCard.modelData.displayName)
                      }
                    }
                  }

                  ActionBtn {
                    width: (parent.width - Style.space(6)) / 2
                    text: strings.t("parent.deny")
                    enabled: !root.famService || !root.famService.actionBusy
                    onClicked: {
                      if (root.famService && root.famService.denyRequest(reqCard.modelData.id)) {
                        root.localFeedback = strings.t("parent.requestDenied").arg(reqCard.modelData.displayName)
                      }
                    }
                  }
                }
              }
            }
          }
        }

        // Calm household summary (parent view — click any child to jump to their Activity report)
        Column {
          visible: root.isParentView && root.famState.daemonReachable && root.famState.children.length > 0
          width: parent.width
          spacing: Style.space(6)

          SectionHeader { text: strings.t("parent.household") }
          Repeater {
            model: root.famState.children
            delegate: Ui.CursorSurface {
              id: kidRowItem
              required property var modelData
              width: parent.width
              implicitHeight: kidInfoRow.implicitHeight + Style.space(10)
              foreground: root.panelForeground
              accent: root.panelAccent
              hasCursor: kidRowMa.containsMouse

              InfoRow {
                id: kidInfoRow
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.leftMargin: Style.space(6)
                anchors.rightMargin: Style.space(6)
                label: kidRowItem.modelData.displayName
                value: root.kidSummaryStatus(kidRowItem.modelData)
                valueColor: !kidRowItem.modelData.allowed
                  ? root.panelUrgent
                  : (kidRowItem.modelData.focusActive ? root.panelAccent : root.panelForeground)
              }

              MouseArea {
                id: kidRowMa
                anchors.fill: parent
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: {
                  if (root.famService && kidRowItem.modelData.username) {
                    if (root.famService.openDashboard("activity/" + kidRowItem.modelData.username)) root.close()
                  }
                }
              }
            }
          }
          // One child's feedback shows under the grant buttons, unless they have no cap and so no buttons.
          BodyLabel {
            visible: root.localFeedback !== "" && (root.famState.childCount !== 1 || (root.famState.managed && !Model.canRequestGeneralTime(root.famState)))
            opacity: 0.78
            text: root.localFeedback
          }
        }

        // Usage breakdown (kid view: simple 1-line summary)
        Column {
          visible: root.isKidView && root.famState.daemonReachable && root.famState.managed
          width: parent.width
          spacing: Style.space(4)

          InfoRow {
            label: strings.t("status.used")
            value: {
              var used = Model.formatDurationCompact(root.famState.activeSecsToday) || "0m"
              var totalSecs = root.famState.dailyLimitSecs > 0
                ? (root.famState.dailyLimitSecs + Math.max(0, root.famState.bonusSecsToday))
                : 0
              return totalSecs > 0
                ? strings.t("status.usedOf").arg(used).arg(Model.formatDurationCompact(totalSecs))
                : used
            }
          }
          InfoRow {
            visible: !root.famState.allowed && root.famState.nextAllowed !== ""
            label: strings.t("status.backAt")
            value: root.famState.nextAllowed
          }
        }

        // Household Local AI quick launcher (kid view, hidden when locked or disabled)
        Column {
          visible: root.showLocalAiSection
          width: parent.width
          spacing: Style.space(4)

          Item {
            width: parent.width
            implicitHeight: Math.max(localAiHeading.implicitHeight, harnessToggleRow.implicitHeight)

            SectionHeader {
              id: localAiHeading
              text: strings.t("localAi.section")
              anchors.left: parent.left
              anchors.verticalCenter: parent.verticalCenter
            }

            Row {
              id: harnessToggleRow
              visible: root.canSwitchAiHarness
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              spacing: Style.space(4)

              Repeater {
                model: [{ id: "pi", label: "Pi" }, { id: "omp", label: "OMP" }]
                delegate: Ui.CursorSurface {
                  id: harnessPill
                  required property var modelData
                  readonly property bool activeChoice: root.effectiveAiHarness === modelData.id
                  implicitWidth: harnessPillText.implicitWidth + Style.space(10)
                  implicitHeight: harnessPillText.implicitHeight + Style.space(4)
                  foreground: root.panelForeground
                  accent: root.panelAccent
                  hasCursor: activeChoice || harnessPillMa.containsMouse

                  Text {
                    id: harnessPillText
                    anchors.centerIn: parent
                    textFormat: Text.PlainText
                    text: harnessPill.modelData.label
                    color: harnessPill.activeChoice ? root.panelAccent : root.panelForeground
                    opacity: harnessPill.activeChoice ? 1.0 : 0.65
                    font.family: root.uiFont
                    font.pixelSize: Style.font.caption
                    font.bold: harnessPill.activeChoice
                  }

                  MouseArea {
                    id: harnessPillMa
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: root.selectedAiHarness = harnessPill.modelData.id
                  }
                }
              }
            }
          }

          Repeater {
            model: root.localAiState.models
            delegate: Ui.CursorSurface {
              id: localAiRow
              required property var modelData
              readonly property bool canLaunch: modelData.active === true && (!root.famService || !root.famService.actionBusy)
              width: parent.width
              implicitHeight: localAiRowContent.implicitHeight + Style.space(8)
              foreground: root.panelForeground
              accent: root.panelAccent
              hasCursor: localAiRow.canLaunch && localAiMa.containsMouse

              Item {
                id: localAiRowContent
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.leftMargin: Style.space(4)
                anchors.rightMargin: Style.space(4)
                implicitHeight: Math.max(localAiMeta.implicitHeight, localAiAction.implicitHeight)

                Row {
                  id: localAiMeta
                  anchors.left: parent.left
                  anchors.right: localAiAction.left
                  anchors.rightMargin: Style.space(8)
                  anchors.verticalCenter: parent.verticalCenter
                  spacing: Style.space(6)

                  Rectangle {
                    width: Style.space(6)
                    height: Style.space(6)
                    radius: width / 2
                    anchors.verticalCenter: parent.verticalCenter
                    color: localAiRow.modelData.active ? root.panelAccent : Commons.Color.muted
                    opacity: localAiRow.modelData.active ? 0.95 : 0.55
                  }

                  Text {
                    textFormat: Text.PlainText
                    text: localAiRow.modelData.name + (root.localAiState.host !== "" ? (" · " + root.localAiState.host) : "")
                    elide: Text.ElideRight
                    width: Math.max(Style.space(40), localAiMeta.width - Style.space(12))
                    color: root.panelForeground
                    opacity: localAiRow.modelData.active ? 0.9 : 0.55
                    font.family: root.uiFont
                    font.pixelSize: Style.font.bodySmall
                  }
                }

                Text {
                  id: localAiAction
                  textFormat: Text.PlainText
                  text: localAiRow.modelData.active
                    ? (root.effectiveAiHarness === "omp" ? "OMP" : (root.effectiveAiHarness === "pi" ? "Pi" : strings.t("localAi.open")))
                    : strings.t("localAi.offline")
                  color: localAiRow.modelData.active ? root.panelAccent : Commons.Color.muted
                  opacity: localAiRow.modelData.active ? 1.0 : 0.65
                  font.family: root.uiFont
                  font.pixelSize: Style.font.bodySmall
                  font.bold: localAiRow.modelData.active
                  anchors.right: parent.right
                  anchors.verticalCenter: parent.verticalCenter
                }
              }

              MouseArea {
                id: localAiMa
                anchors.fill: parent
                enabled: localAiRow.canLaunch
                hoverEnabled: localAiRow.canLaunch
                cursorShape: localAiRow.canLaunch ? Qt.PointingHandCursor : Qt.ArrowCursor
                onClicked: {
                  if (localAiRow.canLaunch) root.launchLocalAiModel(localAiRow.modelData)
                }
              }
            }
          }
        }

        // Active app, game & website rules (kid view — especially helpful during open daytime)
        Column {
          visible: root.isKidView && root.famState.daemonReachable && root.famState.managed && (root.famState.activeAppLimits.length > 0 || root.famState.requestableGames.length > 0 || root.famState.activeWebRulesCount > 0)
          width: parent.width
          spacing: Style.space(4)

          SectionHeader { text: strings.t("rules.section") }

          Repeater {
            model: root.famState.activeAppLimits
            delegate: Ui.CursorSurface {
              id: appLimitRow
              required property var modelData
              readonly property bool canAsk: !root.requestBlocked && Model.appLimitTargetKey(modelData) !== ""
              width: parent.width
              implicitHeight: appLimitContent.implicitHeight + Style.space(8)
              foreground: root.panelForeground
              accent: root.panelAccent
              hasCursor: appLimitRow.canAsk && appLimitMa.containsMouse

              Item {
                id: appLimitContent
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.leftMargin: Style.space(4)
                anchors.rightMargin: Style.space(4)
                implicitHeight: Math.max(appLimitLabel.implicitHeight, appLimitVal.implicitHeight)

                Text {
                  id: appLimitLabel
                  textFormat: Text.PlainText
                  text: appLimitRow.modelData.label
                  elide: Text.ElideRight
                  color: root.panelForeground
                  opacity: 0.78
                  font.family: root.uiFont
                  font.pixelSize: Style.font.bodySmall
                  anchors.left: parent.left
                  anchors.right: appLimitVal.left
                  anchors.rightMargin: Style.space(8)
                  anchors.verticalCenter: parent.verticalCenter
                }

                Text {
                  id: appLimitVal
                  textFormat: Text.PlainText
                  text: !appLimitRow.modelData.allowedNow && appLimitRow.canAsk
                    ? strings.t("rules.askAction").arg(root.appLimitStatusText(appLimitRow.modelData))
                    : root.appLimitStatusText(appLimitRow.modelData)
                  color: !appLimitRow.modelData.allowedNow
                    ? (appLimitRow.modelData.action === "limit" ? root.panelUrgent : root.panelAccent)
                    : (appLimitRow.modelData.remainingSecs >= 0 && appLimitRow.modelData.remainingSecs <= 300 ? root.panelWarning : root.panelForeground)
                  font.family: root.uiFont
                  font.pixelSize: Style.font.bodySmall
                  font.bold: true
                  anchors.right: parent.right
                  anchors.verticalCenter: parent.verticalCenter
                }
              }

              MouseArea {
                id: appLimitMa
                anchors.fill: parent
                enabled: appLimitRow.canAsk
                hoverEnabled: appLimitRow.canAsk
                cursorShape: appLimitRow.canAsk ? Qt.PointingHandCursor : Qt.ArrowCursor
                onClicked: {
                  if (appLimitRow.canAsk) root.openAppRequest(appLimitRow.modelData)
                }
              }
            }
          }

          // Pick a specific installed game (e.g. Stardew Valley, Sober) to request individually
          Ui.CursorSurface {
            id: pickGameToggle
            visible: root.famState.requestableGames.length > 0
            width: parent.width
            implicitHeight: pickGameToggleRow.implicitHeight + Style.space(8)
            foreground: root.panelForeground
            accent: root.panelAccent
            current: root.showGamePicker
            hasCursor: pickGameMa.containsMouse

            Item {
              id: pickGameToggleRow
              anchors.left: parent.left
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              anchors.leftMargin: Style.space(4)
              anchors.rightMargin: Style.space(4)
              implicitHeight: Math.max(pickGameLbl.implicitHeight, pickGameCount.implicitHeight)

              Text {
                id: pickGameLbl
                textFormat: Text.PlainText
                text: root.showGamePicker ? strings.t("rules.hideGames") : strings.t("rules.pickGame")
                elide: Text.ElideRight
                color: root.panelAccent
                font.family: root.uiFont
                font.pixelSize: Style.font.bodySmall
                font.bold: true
                anchors.left: parent.left
                anchors.right: pickGameCount.left
                anchors.rightMargin: Style.space(8)
                anchors.verticalCenter: parent.verticalCenter
              }

              Text {
                id: pickGameCount
                textFormat: Text.PlainText
                text: strings.tn("rules.gamesCount", root.famState.requestableGames.length).arg(Commons.I18n.formatNumber(root.famState.requestableGames.length)) + (root.showGamePicker ? " \u25B4" : " \u25BE")
                color: root.panelForeground
                opacity: 0.72
                font.family: root.uiFont
                font.pixelSize: Style.font.bodySmall
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
              }
            }

            MouseArea {
              id: pickGameMa
              anchors.fill: parent
              hoverEnabled: true
              cursorShape: Qt.PointingHandCursor
              onClicked: root.showGamePicker = !root.showGamePicker
            }
          }

          Rectangle {
            visible: root.showGamePicker && root.famState.requestableGames.length > 0
            width: parent.width
            implicitHeight: Math.min(gamePickerCol.implicitHeight, Style.space(180)) + Style.space(8)
            radius: Style.cornerRadius
            color: Qt.alpha(root.panelForeground, 0.04)
            border.width: Style.normalBorderWidth
            border.color: Qt.alpha(root.panelForeground, 0.12)

            Flickable {
              anchors.fill: parent
              anchors.margins: Style.space(4)
              contentWidth: width
              contentHeight: gamePickerCol.implicitHeight
              clip: true
              boundsBehavior: Flickable.StopAtBounds

              Column {
                id: gamePickerCol
                width: parent.width
                spacing: Style.space(2)

                Repeater {
                  model: root.famState.requestableGames
                  delegate: Ui.CursorSurface {
                    id: gameRow
                    required property var modelData
                    readonly property bool canAsk: !root.requestBlocked
                    width: parent.width
                    implicitHeight: gameRowInner.implicitHeight + Style.space(6)
                    foreground: root.panelForeground
                    accent: root.panelAccent
                    hasCursor: gameRow.canAsk && gameRowMa.containsMouse

                    Item {
                      id: gameRowInner
                      anchors.left: parent.left
                      anchors.right: parent.right
                      anchors.verticalCenter: parent.verticalCenter
                      anchors.leftMargin: Style.space(6)
                      anchors.rightMargin: Style.space(6)
                      implicitHeight: Math.max(gameNameTxt.implicitHeight, gameStatusTxt.implicitHeight)

                      Text {
                        id: gameNameTxt
                        textFormat: Text.PlainText
                        text: gameRow.modelData.label
                        elide: Text.ElideRight
                        color: root.panelForeground
                        opacity: gameRow.canAsk || gameRow.modelData.allowedNow ? 0.88 : 0.58
                        font.family: root.uiFont
                        font.pixelSize: Style.font.bodySmall
                        anchors.left: parent.left
                        anchors.right: gameStatusTxt.left
                        anchors.rightMargin: Style.space(8)
                        anchors.verticalCenter: parent.verticalCenter
                      }

                      Text {
                        id: gameStatusTxt
                        textFormat: Text.PlainText
                        text: gameRow.modelData.allowedNow && gameRow.modelData.remainingSecs >= 0
                          ? strings.t("status.remaining").arg(Model.formatDurationCompact(gameRow.modelData.remainingSecs))
                          : (gameRow.canAsk ? strings.t("rules.gameAsk") : strings.t("rules.blocked"))
                        color: gameRow.modelData.allowedNow
                          ? (gameRow.modelData.remainingSecs >= 0 && gameRow.modelData.remainingSecs <= 300 ? root.panelWarning : root.panelForeground)
                          : (gameRow.canAsk ? root.panelAccent : root.panelForeground)
                        opacity: gameRow.canAsk || gameRow.modelData.allowedNow ? 1.0 : 0.6
                        font.family: root.uiFont
                        font.pixelSize: Style.font.bodySmall
                        font.bold: true
                        anchors.right: parent.right
                        anchors.verticalCenter: parent.verticalCenter
                      }
                    }

                    MouseArea {
                      id: gameRowMa
                      anchors.fill: parent
                      enabled: gameRow.canAsk
                      hoverEnabled: gameRow.canAsk
                      cursorShape: gameRow.canAsk ? Qt.PointingHandCursor : Qt.ArrowCursor
                      onClicked: {
                        if (gameRow.canAsk) root.openSpecificGameRequest(gameRow.modelData)
                      }
                    }
                  }
                }
              }
            }
          }

          BodyLabel {
            visible: !root.requestBlocked && root.famState.activeAppLimits.length > 0 && root.famState.requestableGames.length === 0
            opacity: 0.52
            text: strings.t("rules.tapToAsk")
          }

          BodyLabel {
            visible: root.requestBlocked && !Model.canRequestGeneralTime(root.famState) && root.requestBlockedHint !== ""
            opacity: 0.78
            text: root.requestBlockedHint
          }

          InfoRow {
            visible: root.famState.activeWebRulesCount > 0
            label: strings.t("rules.webSites")
            value: strings.tn("rules.webSitesCount", root.famState.activeWebRulesCount).arg(Commons.I18n.formatNumber(root.famState.activeWebRulesCount))
          }
        }

        Ui.PanelSeparator { visible: root.famState.daemonReachable && root.famState.managed && ((root.isKidView && (root.famState.timeBankMins > 0 || Model.canRequestGeneralTime(root.famState))) || (root.famState.childCount === 1 && Model.canRequestGeneralTime(root.famState))); foreground: root.panelForeground }

        // Earned Time Bank self-redemption (kid view with saved chore minutes)
        Column {
          visible: root.isKidView && root.famState.daemonReachable && root.famState.managed && root.famState.timeBankMins > 0
          width: parent.width
          spacing: Style.space(8)

          SectionHeader {
            text: strings.t("bank.section").arg(root.famState.timeBankMins)
          }

          Row {
            width: parent.width
            spacing: Style.space(6)

            Repeater {
              model: [15, 30]
              delegate: ActionBtn {
                required property int modelData
                width: (parent.width - Style.space(6)) / 2
                text: strings.t("bank.use").arg(modelData)
                enabled: root.famState.timeBankMins >= modelData && (!root.famService || !root.famService.actionBusy)
                onClicked: {
                  if (root.famService && root.famService.redeemTimeBank(modelData)) {
                    root.localFeedback = strings.t("bank.redeemed").arg(modelData)
                  }
                }
              }
            }
          }
        }

        // Quick request / grant buttons (in parent view, show when 1 child so target is unambiguous)
        Column {
          visible: root.famState.daemonReachable && root.famState.managed && (root.isKidView || root.famState.childCount === 1) && Model.canRequestGeneralTime(root.famState)
          width: parent.width
          spacing: Style.space(8)

          SectionHeader {
            text: {
              var bedtimeMode = Model.generalRequestKind(root.famState) === "downtime-bypass"
              if (root.famState.isAdmin && !root.famState.callerIsChild) {
                return bedtimeMode ? strings.t("grant.bedtimeSection") : strings.t("grant.section")
              }
              return bedtimeMode ? strings.t("request.bedtimeSection") : strings.t("request.section")
            }
          }

          Row {
            width: parent.width
            spacing: Style.space(6)

            Repeater {
              model: [{ label: "+15m", mins: 15 }, { label: "+30m", mins: 30 }, { label: "+1h", mins: 60 }]
              delegate: ActionBtn {
                required property var modelData
                width: (parent.width - Style.space(12)) / 3
                text: modelData.label
                enabled: (!root.isKidView || !root.requestBlocked) && (!root.famService || !root.famService.actionBusy)
                onClicked: root.triggerRequest(modelData.mins)
              }
            }
          }

          BodyLabel {
            visible: root.requestBlocked && root.requestBlockedHint !== ""
            opacity: 0.78
            text: root.requestBlockedHint
          }

          BodyLabel {
            visible: root.localFeedback !== "" && (!root.requestBlocked || (root.famService && !root.famService.actionOk))
            opacity: 0.78
            text: root.localFeedback
          }
        }

        Ui.PanelSeparator {
          visible: root.famState.daemonReachable && root.famState.isAdmin && !root.isKidView
          foreground: root.panelForeground
        }

        // Guardian console & onboarding (parent/admin sessions only; hidden from kids)
        Column {
          visible: root.famState.daemonReachable && root.famState.isAdmin && !root.isKidView
          width: parent.width
          spacing: Style.space(8)

          SectionHeader {
            text: (root.setupState.loaded && !root.setupState.ownerClaimed) ? strings.t("admin.onboardingTitle") : strings.t("admin.section")
          }

          BodyLabel {
            visible: root.setupState.loaded && !root.setupState.ownerClaimed
            opacity: 0.76
            text: strings.t("admin.onboardingHint")
          }

          ActionBtn {
            visible: root.setupState.loaded && !root.setupState.ownerClaimed
            width: parent.width
            active: true
            text: (root.famService && root.famService.setupBusy) ? strings.t("admin.settingUp") : strings.t("admin.claimOwner")
            enabled: !root.famService || !root.famService.setupBusy
            onClicked: { if (root.famService) root.famService.claimOwnerAndSetup(root.setupState.tailscaleRunning, 8443) }
          }

          // Unclaimed Spoke Pair Code box
          Rectangle {
            visible: root.setupState.loaded && !root.setupState.ownerClaimed && root.setupState.pairEligible && root.setupState.pairCode !== ""
            width: parent.width
            implicitHeight: pairCodeCol.implicitHeight + Style.space(12)
            radius: Style.cornerRadius
            color: Qt.alpha(root.panelAccent, 0.12)
            border.width: Style.normalBorderWidth
            border.color: Qt.alpha(root.panelAccent, 0.4)

            Column {
              id: pairCodeCol
              anchors.left: parent.left; anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter
              anchors.margins: Style.space(8)
              spacing: Style.space(2)

              BodyLabel {
                opacity: 0.78
                text: strings.t("admin.pairCodeTitle").arg(root.setupState.pairChallengeHub !== "" ? root.setupState.pairChallengeHub : "Vesper Hub")
              }
              Text {
                width: parent.width
                textFormat: Text.PlainText
                text: root.setupState.pairCode
                color: root.panelForeground
                font.family: root.uiFont
                font.pixelSize: Style.font.title
                font.bold: true
              }
              BodyLabel { opacity: 0.72; text: strings.t("admin.pairCodeHint") }
              Row {
                visible: root.setupState.pairChallengeHub !== ""
                width: parent.width
                spacing: Style.space(6)
                ActionBtn {
                  width: (parent.width - Style.space(6)) / 2
                  text: strings.t("admin.pairAccept")
                  active: true
                  enabled: !root.famService || !root.famService.actionBusy
                  onClicked: {
                    if (root.famService && root.famService.acceptPairChallenge()) {
                      root.localFeedback = strings.t("admin.pairAccepted")
                    }
                  }
                }
                ActionBtn {
                  width: (parent.width - Style.space(6)) / 2
                  text: strings.t("admin.pairDecline")
                  enabled: !root.famService || !root.famService.actionBusy
                  onClicked: { if (root.famService) root.famService.rejectPairChallenge() }
                }
              }
            }
          }

          // Show setup checklist rows only while first-run setup is incomplete
          InfoRow {
            visible: root.setupState.loaded && !root.setupState.ownerClaimed
            label: strings.t("admin.tailscale")
            value: root.setupState.serveActive ? (":" + root.setupState.servePort)
              : (root.setupState.tailscaleRunning ? strings.t("admin.notExposed") : strings.t("admin.offline"))
          }
          InfoRow {
            visible: root.setupState.loaded && !root.setupState.pinConfigured
            label: strings.t("admin.pin")
            value: strings.t("admin.notSet")
          }

          ActionBtn {
            visible: root.setupState.loaded
            width: parent.width
            active: root.setupState.ownerClaimed
            text: strings.t("admin.openDashboard")
            onClicked: {
              const route = (root.famState && root.famState.pendingRequests > 0) ? "requests" : "overview"
              if (root.famService && root.famService.openDashboard(route)) root.close()
            }
          }

          Row {
            visible: root.setupState.loaded && root.setupState.childCount > 0
            width: parent.width
            spacing: Style.space(8)

            ActionBtn {
              width: root.famState.anyLocked ? (parent.width - Style.space(8)) / 2 : parent.width
              text: strings.t("admin.pauseDinner")
              enabled: !root.famService || !root.famService.actionBusy
              onClicked: { if (root.famService) root.famService.pauseFamily(60, "Dinner") }
            }
            ActionBtn {
              visible: root.famState.anyLocked
              width: (parent.width - Style.space(8)) / 2
              text: strings.t("admin.resumeAll")
              enabled: !root.famService || !root.famService.actionBusy
              onClicked: { if (root.famService) root.famService.resumeFamily() }
            }
          }

          ActionBtn {
            visible: root.setupState.loaded && root.setupState.ownerClaimed && !root.setupState.serveActive && root.setupState.tailscaleInstalled
            width: parent.width
            text: (root.famService && root.famService.setupBusy) ? strings.t("admin.enablingTailscale") : strings.t("admin.enableTailscale")
            enabled: !root.famService || !root.famService.setupBusy
            onClicked: { if (root.famService) root.famService.enableTailscaleServe(8443) }
          }

          BodyLabel { visible: !root.famState.managed && root.localFeedback !== ""; opacity: 0.78; text: root.localFeedback }
        }

        // Footer actions (kid view: Parent unlock button only when locked; parent view: clean Refresh button)
        Row {
          visible: !root.isKidView || (root.famState.daemonReachable && !root.famState.allowed)
          width: parent.width
          spacing: Style.space(8)

          ActionBtn {
            visible: root.isKidView && root.famState.daemonReachable && root.famState.managed && !root.famState.allowed
            width: parent.width
            active: true
            text: strings.t("pin.open")
            onClicked: root.openParentUnlock()
          }
          ActionBtn {
            visible: !root.isKidView
            width: parent.width
            text: strings.t("action.refresh")
            onClicked: {
              if (root.famService) {
                root.famService.refresh()
                if (root.famState.isAdmin) root.famService.refreshSetup()
              }
            }
          }
        }

        Item {
          visible: root.pluginVersion !== "" || (root.isKidView && root.famState.daemonReachable && root.famState.allowed)
          width: parent.width
          implicitHeight: Math.max(parentUnlockLink.implicitHeight, versionFooterText.implicitHeight)

          Text {
            id: parentUnlockLink
            visible: root.isKidView && root.famState.daemonReachable && root.famState.allowed
            anchors.left: parent.left
            anchors.verticalCenter: parent.verticalCenter
            textFormat: Text.PlainText
            text: strings.t("pin.open")
            color: root.panelForeground
            opacity: parentUnlockArea.containsMouse ? 0.95 : 0.62
            font.family: root.uiFont
            font.pixelSize: Style.font.bodySmall

            MouseArea {
              id: parentUnlockArea
              anchors.fill: parent
              hoverEnabled: true
              cursorShape: Qt.PointingHandCursor
              onClicked: root.openParentUnlock()
            }
          }

          Text {
            id: versionFooterText
            visible: root.footerVersionLabel !== ""
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            textFormat: Text.PlainText
            opacity: 0.58
            color: root.panelForeground
            font.family: root.uiFont
            font.pixelSize: Style.font.bodySmall
            text: root.footerVersionLabel
          }
        }
      }
    }
  }

  component SectionHeader: Ui.PanelSectionHeader {
    foreground: root.panelForeground
    fontFamily: root.uiFont
    font.capitalization: Font.AllUppercase
    font.letterSpacing: 0.6
  }

  component ActionBtn: Ui.Button {
    bordered: true
    focusable: true
    foreground: root.panelForeground
    accent: root.panelAccent
    fontFamily: root.uiFont
    fontSize: Style.font.bodySmall
    horizontalPadding: Style.spacing.controlPaddingX
    verticalPadding: Style.spacing.controlPaddingY + Style.space(2)
    opacity: enabled ? 1.0 : 0.5
  }

  component BodyLabel: Text {
    width: parent ? parent.width : 0
    textFormat: Text.PlainText
    wrapMode: Text.WordWrap
    color: root.panelForeground
    font.family: root.uiFont
    font.pixelSize: Style.font.bodySmall
  }

  component AccentBanner: Rectangle {
    property string text: ""
    width: parent ? parent.width : 0
    implicitHeight: bannerLbl.implicitHeight + Style.space(12)
    radius: Style.cornerRadius
    color: Qt.alpha(root.panelAccent, 0.16)
    border.width: Style.normalBorderWidth
    border.color: Qt.alpha(root.panelAccent, 0.5)

    BodyLabel {
      id: bannerLbl
      anchors.left: parent.left; anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter
      anchors.margins: Style.space(8)
      text: parent.text
      font.bold: true
    }
  }

  component InfoRow: Item {
    property string label: ""
    property string value: ""
    property color valueColor: root.panelForeground
    width: parent ? parent.width : 0
    implicitHeight: Math.max(leftLabel.implicitHeight, rightValue.implicitHeight)

    Text {
      id: leftLabel
      textFormat: Text.PlainText
      text: parent.label
      elide: Text.ElideRight
      color: root.panelForeground
      opacity: 0.65
      font.family: root.uiFont
      font.pixelSize: Style.font.bodySmall
      anchors.left: parent.left
      anchors.right: rightValue.left
      anchors.rightMargin: Style.space(8)
      anchors.verticalCenter: parent.verticalCenter
    }

    Text {
      id: rightValue
      textFormat: Text.PlainText
      text: parent.value
      color: parent.valueColor
      font.family: root.uiFont
      font.pixelSize: Style.font.bodySmall
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
    }
  }
}
