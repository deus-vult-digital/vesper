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
  // What text here can stand on: the popout, a highlighted row and the tinted cards.
  readonly property var panelSurfaces: [Qt.alpha(panelForeground, 0), Style.selectedFillFor(panelForeground, panelAccent), Qt.alpha(panelAccent, 0.16), Qt.alpha(panelWarning, 0.12)]
    .map(fill => Qt.tint(Commons.Color.popups.background, fill))

  readonly property var famService: {
    var sh = root.bar ? root.bar.shell : null
    if (!sh) return null
    if (typeof sh.serviceFor === "function") return sh.serviceFor(root.pluginId)
    return sh.services ? (sh.services[root.pluginId] || null) : null
  }

  readonly property var famState: famService && famService.familyState ? famService.familyState : Model.defaultState()
  readonly property bool actionBusy: Boolean(famService && famService.actionBusy)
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
  readonly property string requestBlockedHint: requestBlocked ? Model.requestBlockHint(famState, strings) : ""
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
      if (kid.lockReason === "manual_lock") return strings.t(kid.lockPending ? "parent.statusPausing" : "parent.statusPaused")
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
        return strings.t(lim.members ? "rules.usedUp" : "rules.limitReached")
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
  // What a parent said this new computer is, in a home that already has a Hub: "", "child" or "other".
  property string newComputerIs: ""
  readonly property bool isUnclaimed: setupState.loaded && !setupState.ownerClaimed
  readonly property bool asksWhatThisIs: isUnclaimed && setupState.pairHub !== ""
  onOpenedChanged: {
    if (!opened) showGamePicker = false
  }

  function syncServiceSettings() {
    if (!famService || typeof famService.configure !== "function") return
    famService.configure(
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

  function openAppRequest(targetKey, givenLabel, reason) {
    if (!targetKey || !famService || root.requestBlocked) return
    var label = givenLabel || Model.formatAppTarget(targetKey, famState)
    root.close()
    famService.summonOverlay({
      mode: "request",
      appKey: targetKey,
      appLabel: label,
      targetUser: famState.username,
      message: reason || strings.t("request.appMessage").arg(label),
      enforced: false
    })
  }

  function launchLocalAiModel(modelItem) {
    if (!modelItem || !famService || !root.localAiState.host || !modelItem.recipe) return
    var harness = root.effectiveAiHarness
    famService.launchLocalAi(root.localAiState.host, modelItem.recipe, harness)
    root.close()
  }

  function pendingLabel() {
    return strings.tn("status.pendingRequests", famState.pendingRequests).arg(Commons.I18n.formatNumber(famState.pendingRequests))
  }

  function tooltip() {
    if (opened) return ""
    if (!famState.daemonReachable) return strings.t("tooltip.offline")
    if (isParentView) {
      if (famState.movedTo !== "") return strings.t("tooltip.moved").arg(famState.movedTo)
      if (famState.pendingRequests > 0) return pendingLabel()
      if (needsShellReload) return strings.t("tooltip.reloadShell").arg(famService.targetReloadVersion)
      if (hasUpstreamUpdate) return updateSummary.tooltipText
      if (famState.activeCount > 0) return strings.t("tooltip.parentAllGood").arg(Commons.I18n.formatNumber(famState.activeCount))
      return strings.t("tooltip.parentIdle")
    }
    if (remoteViewing) return strings.t("remote.viewingTooltip").arg(remoteGuardianName)
    if (focusActive) return strings.t("focus.tooltip").arg(famState.focusReason || strings.t("focus.defaultReason"))
    if (!famState.managed) return famState.pendingRequests > 0 ? pendingLabel() : strings.t("status.unmanaged")
    if (!famState.allowed) return strings.t(famState.lockReason === "disabled" ? "lock.disabled" : "tooltip.locked")
    const unlimited = Model.isUnlimitedDaytime(famState)
    if (famState.limitedByWindow && famState.windowEndsAt !== "" && remainingLabel !== "") {
      return strings.t(unlimited ? "tooltip.openUntilBedtime" : "tooltip.untilBedtime").arg(remainingLabel).arg(famState.windowEndsAt)
    }
    if (unlimited) return strings.t("tooltip.openUnlimited")
    return strings.t("tooltip.active").arg(remainingLabel || strings.t("status.unlimited"))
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
    tooltipText: Model.sanitizePlainText(root.tooltip(), 120)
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

          Txt {
            id: heroIcon
            text: root.shieldGlyph
            tint: (root.isUrgent || (root.isParentView && root.famState.pendingRequests > 0))
              ? (root.isUrgent ? root.panelUrgent : root.panelAccent)
              : (root.isWarning ? root.panelWarning : root.panelForeground)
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

            Txt {
              width: parent.width
              text: root.isParentView ? strings.t("app.title") : (root.famState.displayName || strings.t("app.title"))
              elide: Text.ElideRight
              font.pixelSize: Style.font.title
              font.bold: true
            }

            Txt {
              width: parent.width
              elide: Text.ElideRight
              tint: root.isUrgent ? root.panelUrgent : root.panelForeground
              strength: root.isUrgent ? 0.92 : 0.65
              font.pixelSize: Style.font.caption
              font.bold: true
              font.capitalization: Font.AllUppercase
              font.letterSpacing: 1.2
              text: {
                if (!root.famState.daemonReachable) return strings.t("status.offline")
                if (root.isParentView) {
                  if (root.famState.movedTo !== "") return strings.t("moved.subtitle").arg(root.famState.movedTo)
                  if (root.famState.pendingRequests > 0) return root.pendingLabel()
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

          Txt {
            id: heroRemaining
            visible: root.isKidView && root.famState.daemonReachable && root.famState.managed && root.remainingLabel !== ""
            text: root.remainingLabel
            tint: root.isUrgent ? root.panelUrgent : (root.isWarning ? root.panelWarning : root.panelForeground)
            font.pixelSize: Style.font.title
            font.bold: true
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
          }
        }

        // Reload suggestion when newer plugin files are already on disk waiting for a shell restart (parent view only)
        Card {
          visible: root.isParentView && root.famService && root.famService.shellReloadRecommended

          BodyLabel {
            font.bold: true
            text: strings.t("update.reloadTitle").arg(root.famService ? (root.famService.targetReloadVersion || root.daemonVersion || root.pluginVersion) : root.pluginVersion)
          }

          BodyLabel {
            strength: 0.78
            text: strings.t("update.reloadBody")
          }

          ActionBtn {
            active: true
            enabled: !root.famService || !root.famService.shellRestarting
            text: (root.famService && root.famService.shellRestarting) ? strings.t("update.reloading") : strings.t("update.reloadAction")
            onClicked: {
              if (root.famService) root.famService.restartOmarchyShell()
            }
          }
        }

        // Diagnostic notice when vesperd is ahead of the plugin files on disk (parent view only)
        Card {
          visible: root.isParentView && root.famService && root.famService.pluginFilesOutdated
          tint: root.panelWarning
          spacing: Style.space(4)

          BodyLabel {
            font.bold: true
            text: strings.t("update.outdatedTitle").arg(root.pluginVersion).arg((root.famService && root.famService.localPeerVersion !== "") ? root.famService.localPeerVersion : root.daemonVersion)
          }

          BodyLabel {
            strength: 0.78
            text: strings.t("update.outdatedBody")
          }
        }

        // Upstream / fleet / local Vesper update notice (parent view only)
        Card {
          objectName: "updateCard"
          visible: root.hasUpstreamUpdate
          tint: root.hasActionableUpdate ? root.panelAccent : root.panelForeground
          fill: root.hasActionableUpdate ? 0.12 : 0.06
          edge: root.hasActionableUpdate ? 0.45 : 0.22

          BodyLabel {
            objectName: "updateCardTitle"
            font.bold: true
            text: (root.updateSummary && root.updateSummary.titleText !== "")
              ? root.updateSummary.titleText
              : strings.t("update.availableTitle").arg(root.famService ? root.famService.latestReleaseVersion : "")
          }

          BodyLabel {
            objectName: "updateCardSummary"
            strength: 0.84
            text: (root.updateSummary && root.updateSummary.summaryLine !== "")
              ? root.updateSummary.summaryLine
              : strings.t("update.availableBody")
                  .arg(root.daemonVersion || root.pluginVersion)
                  .arg((root.famService && root.famService.latestReleaseSource !== "") ? root.famService.latestReleaseSource : "pkg.deusvult.dev")
          }

          BodyLabel {
            objectName: "updateCardDetail"
            visible: root.updateSummary && root.updateSummary.detailLine !== ""
            strength: 0.68
            text: root.updateSummary ? root.updateSummary.detailLine : ""
          }

          ButtonRow {

            ActionBtn {
              objectName: "updateNowBtn"
              visible: root.updateSummary && root.updateSummary.canUpdateNow === true
              width: (parent.width - Style.space(6)) / 2
              active: true
              enabled: !root.actionBusy && !(root.famService && root.famService.selfUpdating)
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

        // This computer has the family's AI model but can't share it yet
        Section {
          objectName: "localAiHostNotice"
          visible: root.isParentView && root.famService && root.famService.localAiHost.problem !== ""
          spacing: Style.space(6)

          BodyLabel { font.bold: true; text: strings.t("localAi.needsYou") }
          BodyLabel { strength: 0.84; text: root.famService ? root.famService.localAiHost.problem : "" }
          ActionBtn {
            objectName: "allowSharingBtn"
            visible: root.famService && root.famService.localAiHost.needsOperator
            active: true
            enabled: !(root.famService && root.famService.localAiHostBusy)
            text: strings.t("localAi.allowSharing")
            onClicked: root.famService.hostLocalAi(true)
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
        Section {
          visible: root.isParentView && root.famState.daemonReachable && root.famState.pendingRequestItems.length > 0

          SectionHeader { text: strings.t("parent.requests") }
          Repeater {
            model: root.famState.pendingRequestItems
            delegate: Card {
              id: reqCard
              required property var modelData
              fill: 0.10
              edge: 0.40

              InfoRow {
                label: reqCard.modelData.displayName
                labelOpacity: 1
                labelBold: true
                value: root.requestSummary(reqCard.modelData)
                valueColor: root.panelAccent
                valueBold: true
              }

              BodyLabel {
                visible: reqCard.modelData.note !== ""
                strength: 0.78
                text: "\u201C" + reqCard.modelData.note + "\u201D"
              }

              ButtonRow {

                ActionBtn {
                  width: (parent.width - Style.space(6)) / 2
                  text: strings.t("parent.approve")
                  active: true
                  enabled: !root.actionBusy
                  onClicked: {
                    if (root.famService && root.famService.approveRequest(reqCard.modelData.id)) {
                      root.localFeedback = strings.t("parent.requestApproved").arg(reqCard.modelData.displayName)
                    }
                  }
                }

                ActionBtn {
                  width: (parent.width - Style.space(6)) / 2
                  text: strings.t("parent.deny")
                  enabled: !root.actionBusy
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

        // Calm household summary (parent view — click any child to jump to their Activity report)
        Section {
          visible: root.isParentView && root.famState.daemonReachable && root.famState.children.length > 0
          spacing: Style.space(6)

          SectionHeader { text: strings.t("parent.household") }
          Repeater {
            model: root.famState.children
            delegate: TapRow {
              id: kidRow
              required property var modelData
              inset: Style.space(6)
              pad: Style.space(10)
              label: modelData.displayName
              value: root.kidSummaryStatus(modelData)
              valueColor: !modelData.allowed ? root.panelUrgent : (modelData.focusActive ? root.panelAccent : root.panelForeground)
              onTapped: {
                if (root.famService && kidRow.modelData.username) {
                  if (root.famService.openDashboard("activity/" + kidRow.modelData.username)) root.close()
                }
              }
            }
          }
          // One child's feedback shows under the grant buttons, unless they have no cap and so no buttons.
          BodyLabel {
            visible: root.localFeedback !== "" && (root.famState.childCount !== 1 || (root.famState.managed && !Model.canRequestGeneralTime(root.famState)))
            strength: 0.78
            text: root.localFeedback
          }
        }

        // Usage breakdown (kid view: simple 1-line summary)
        Section {
          visible: root.isKidView && root.famState.daemonReachable && root.famState.managed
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
        Section {
          visible: root.showLocalAiSection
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

                  Txt {
                    id: harnessPillText
                    anchors.centerIn: parent
                    text: harnessPill.modelData.label
                    tint: harnessPill.activeChoice ? root.panelAccent : root.panelForeground
                    strength: harnessPill.activeChoice ? 1.0 : 0.65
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
            delegate: TapRow {
              id: localAiRow
              required property var modelData
              canTap: modelData.active === true && !root.actionBusy
              label: modelData.name + (root.localAiState.host !== "" ? (" · " + root.localAiState.host) : "")
              labelIndent: Style.space(12)
              labelOpacity: modelData.active ? 0.9 : 0.55
              value: modelData.active
                ? (root.effectiveAiHarness === "omp" ? "OMP" : (root.effectiveAiHarness === "pi" ? "Pi" : strings.t("localAi.open")))
                : strings.t("localAi.offline")
              valueColor: modelData.active ? root.panelAccent : Commons.Color.muted
              valueOpacity: modelData.active ? 1.0 : 0.65
              valueBold: modelData.active
              onTapped: root.launchLocalAiModel(modelData)

              Rectangle {
                x: localAiRow.inset
                width: Style.space(6)
                height: Style.space(6)
                radius: width / 2
                anchors.verticalCenter: parent.verticalCenter
                color: localAiRow.modelData.active ? root.panelAccent : Commons.Color.muted
                opacity: localAiRow.modelData.active ? 0.95 : 0.55
              }
            }
          }
        }

        // Active app, game & website rules (kid view — especially helpful during open daytime)
        Section {
          visible: root.isKidView && root.famState.daemonReachable && root.famState.managed && (root.famState.activeAppLimits.length > 0 || root.famState.requestableGames.length > 0 || root.famState.activeWebRulesCount > 0)
          spacing: Style.space(4)

          SectionHeader { text: strings.t("rules.section") }

          Repeater {
            model: root.famState.activeAppLimits
            delegate: TapRow {
              required property var modelData
              readonly property string statusText: root.appLimitStatusText(modelData)
              // A website is asked for by its address.
              readonly property string target: modelData.matchType === "category" && modelData.matchValue.indexOf(".") > 0 ? modelData.matchValue : Model.appLimitTargetKey(modelData)
              canTap: !root.requestBlocked && target !== ""
              label: modelData.label
              labelOpacity: 0.78
              detail: modelData.members || ""
              value: !modelData.allowedNow && canTap ? strings.t("rules.askAction").arg(statusText) : statusText
              valueColor: !modelData.allowedNow
                ? (modelData.action === "limit" ? root.panelUrgent : root.panelAccent)
                : (modelData.remainingSecs >= 0 && modelData.remainingSecs <= 300 ? root.panelWarning : root.panelForeground)
              valueBold: true
              onTapped: root.openAppRequest(target, modelData.label, modelData.reason)
            }
          }

          // Pick a specific installed game (e.g. Stardew Valley, Sober) to request individually
          TapRow {
            visible: root.famState.requestableGames.length > 0
            current: root.showGamePicker
            label: root.showGamePicker ? strings.t("rules.hideGames") : strings.t("rules.pickGame")
            labelColor: root.panelAccent
            labelOpacity: 1
            labelBold: true
            value: strings.tn("rules.gamesCount", root.famState.requestableGames.length).arg(Commons.I18n.formatNumber(root.famState.requestableGames.length)) + (root.showGamePicker ? " \u25B4" : " \u25BE")
            valueOpacity: 0.72
            onTapped: root.showGamePicker = !root.showGamePicker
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

              Section {
                id: gamePickerCol
                spacing: Style.space(2)

                Repeater {
                  model: root.famState.requestableGames
                  delegate: TapRow {
                    required property var modelData
                    canTap: !root.requestBlocked
                    inset: Style.space(6)
                    pad: Style.space(6)
                    label: modelData.label
                    labelOpacity: canTap || modelData.allowedNow ? 0.88 : 0.58
                    value: modelData.allowedNow && modelData.remainingSecs >= 0
                      ? strings.t("status.remaining").arg(Model.formatDurationCompact(modelData.remainingSecs))
                      : (canTap ? strings.t("rules.gameAsk") : strings.t("rules.blocked"))
                    valueColor: modelData.allowedNow
                      ? (modelData.remainingSecs >= 0 && modelData.remainingSecs <= 300 ? root.panelWarning : root.panelForeground)
                      : (canTap ? root.panelAccent : root.panelForeground)
                    valueOpacity: canTap || modelData.allowedNow ? 1.0 : 0.6
                    valueBold: true
                    onTapped: root.openAppRequest(modelData.appKey, modelData.label, "")
                  }
                }
              }
            }
          }

          BodyLabel {
            visible: !root.requestBlocked && root.famState.activeAppLimits.length > 0 && root.famState.requestableGames.length === 0
            strength: 0.52
            text: strings.t("rules.tapToAsk")
          }

          BodyLabel {
            visible: root.requestBlocked && !Model.canRequestGeneralTime(root.famState) && root.requestBlockedHint !== ""
            strength: 0.78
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
        Section {
          visible: root.isKidView && root.famState.daemonReachable && root.famState.managed && root.famState.timeBankMins > 0

          SectionHeader {
            text: strings.t("bank.section").arg(root.famState.timeBankMins)
          }

          ButtonRow {

            Repeater {
              model: [15, 30]
              delegate: ActionBtn {
                required property int modelData
                width: (parent.width - Style.space(6)) / 2
                text: strings.t("bank.use").arg(modelData)
                enabled: root.famState.timeBankMins >= modelData && !root.actionBusy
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
        Section {
          visible: root.famState.daemonReachable && root.famState.managed && (root.isKidView || root.famState.childCount === 1) && Model.canRequestGeneralTime(root.famState)

          SectionHeader {
            text: {
              var bedtimeMode = Model.generalRequestKind(root.famState) === "downtime-bypass"
              if (root.famState.isAdmin && !root.famState.callerIsChild) {
                return bedtimeMode ? strings.t("grant.bedtimeSection") : strings.t("grant.section")
              }
              return bedtimeMode ? strings.t("request.bedtimeSection") : strings.t("request.section")
            }
          }

          ButtonRow {

            Repeater {
              model: [{ label: "+15m", mins: 15 }, { label: "+30m", mins: 30 }, { label: "+1h", mins: 60 }]
              delegate: ActionBtn {
                required property var modelData
                width: (parent.width - Style.space(12)) / 3
                text: modelData.label
                enabled: (!root.isKidView || !root.requestBlocked) && !root.actionBusy
                onClicked: root.triggerRequest(modelData.mins)
              }
            }
          }

          BodyLabel {
            visible: root.requestBlocked && root.requestBlockedHint !== ""
            strength: 0.78
            text: root.requestBlockedHint
          }

          BodyLabel {
            visible: root.localFeedback !== "" && (!root.requestBlocked || (root.famService && !root.famService.actionOk))
            strength: 0.78
            text: root.localFeedback
          }
        }

        Ui.PanelSeparator {
          visible: root.famState.daemonReachable && root.famState.isAdmin && !root.isKidView
          foreground: root.panelForeground
        }

        // Guardian console & onboarding (parent/admin sessions only; hidden from kids)
        Section {
          visible: root.famState.daemonReachable && root.famState.isAdmin && !root.isKidView && root.famState.movedTo === ""

          SectionHeader {
            text: root.asksWhatThisIs ? strings.t("admin.newComputer") : root.isUnclaimed ? strings.t("admin.onboardingTitle") : strings.t("admin.section")
          }

          BodyLabel {
            visible: root.isUnclaimed
            strength: 0.76
            text: root.setupState.pairSearching ? strings.t("admin.searchingHub")
              : !root.asksWhatThisIs ? strings.t("admin.onboardingHint")
              : root.newComputerIs === "child" ? strings.t("admin.childHint")
              : root.newComputerIs === "other" ? strings.t("admin.otherHint")
              : strings.t("admin.hubFound").arg(root.setupState.pairHub)
          }

          ActionBtn {
            visible: root.asksWhatThisIs && root.newComputerIs === ""
            active: true
            text: strings.t("admin.isParent")
            onClicked: { if (root.famService && root.famService.signInAsParent()) root.close() }
          }
          ActionBtn {
            visible: root.asksWhatThisIs && root.newComputerIs === ""
            active: true
            text: strings.t("admin.isChild")
            onClicked: root.newComputerIs = "child"
          }

          ActionBtn {
            visible: root.isUnclaimed && !root.setupState.pairSearching && (!root.asksWhatThisIs || root.newComputerIs === "other")
            active: !root.asksWhatThisIs
            text: (root.famService && root.famService.setupBusy) ? strings.t("admin.settingUp")
              : root.asksWhatThisIs ? strings.t("admin.secondHub") : strings.t("admin.claimOwner")
            enabled: !root.famService || !root.famService.setupBusy
            onClicked: { if (root.famService) root.famService.claimOwnerAndSetup(root.setupState.tailscaleRunning) }
          }
          ActionBtn {
            visible: root.asksWhatThisIs
            text: root.newComputerIs === "" ? strings.t("admin.isOther") : strings.t("admin.back")
            onClicked: root.newComputerIs = root.newComputerIs === "" ? "other" : ""
          }

          // Unclaimed Spoke Pair Code box
          Card {
            visible: root.setupState.loaded && !root.setupState.ownerClaimed && root.setupState.pairEligible && root.setupState.pairCode !== ""
            edge: 0.4
            padding: Style.space(12)
            spacing: Style.space(2)

            BodyLabel {
              strength: 0.78
              text: strings.t("admin.pairCodeTitle").arg(root.setupState.pairChallengeHub !== "" ? root.setupState.pairChallengeHub : "Vesper Hub")
            }
            Txt {
              width: parent.width
              text: root.setupState.pairCode
              font.pixelSize: Style.font.title
              font.bold: true
            }
            BodyLabel { strength: 0.72; text: strings.t("admin.pairCodeHint") }
            ButtonRow {
              visible: root.setupState.pairChallengeHub !== ""
              ActionBtn {
                width: (parent.width - Style.space(6)) / 2
                text: strings.t("admin.pairAccept")
                active: true
                enabled: !root.actionBusy
                onClicked: {
                  if (root.famService && root.famService.acceptPairChallenge()) {
                    root.localFeedback = strings.t("admin.pairAccepted")
                  }
                }
              }
              ActionBtn {
                width: (parent.width - Style.space(6)) / 2
                text: strings.t("admin.pairDecline")
                enabled: !root.actionBusy
                onClicked: { if (root.famService) root.famService.rejectPairChallenge() }
              }
            }
          }

          // Show setup checklist rows only while first-run setup is incomplete
          InfoRow {
            visible: root.isUnclaimed && !root.asksWhatThisIs
            label: strings.t("admin.tailscale")
            value: root.setupState.serveActive ? (":" + root.setupState.servePort)
              : (root.setupState.tailscaleRunning ? strings.t("admin.notExposed") : strings.t("admin.offline"))
          }
          InfoRow {
            visible: root.setupState.loaded && !root.setupState.pinConfigured && !root.asksWhatThisIs
            label: strings.t("admin.pin")
            value: strings.t("admin.notSet")
          }

          ActionBtn {
            visible: root.setupState.loaded && !root.asksWhatThisIs
            active: root.setupState.ownerClaimed
            text: strings.t("admin.openDashboard")
            onClicked: {
              const route = (root.famState && root.famState.pendingRequests > 0) ? "requests" : "overview"
              if (root.famService && root.famService.openDashboard(route)) root.close()
            }
          }

          ButtonRow {
            visible: root.setupState.loaded && root.setupState.childCount > 0
            spacing: Style.space(8)

            ActionBtn {
              width: root.famState.anyLocked ? (parent.width - Style.space(8)) / 2 : parent.width
              text: strings.t("admin.pauseDinner")
              enabled: !root.actionBusy
              onClicked: { if (root.famService) root.famService.pauseFamily(60, "Dinner") }
            }
            ActionBtn {
              visible: root.famState.anyLocked
              width: (parent.width - Style.space(8)) / 2
              text: strings.t("admin.resumeAll")
              enabled: !root.actionBusy
              onClicked: { if (root.famService) root.famService.resumeFamily() }
            }
          }

          ActionBtn {
            visible: root.setupState.loaded && root.setupState.ownerClaimed && !root.setupState.serveActive && root.setupState.tailscaleInstalled
            text: (root.famService && root.famService.setupBusy) ? strings.t("admin.enablingTailscale") : strings.t("admin.enableTailscale")
            enabled: !root.famService || !root.famService.setupBusy
            onClicked: { if (root.famService) root.famService.enableTailscaleServe() }
          }

          BodyLabel { visible: !root.famState.managed && root.localFeedback !== ""; strength: 0.78; text: root.localFeedback }
        }

        // This computer was the Hub. After signing in to the new one, and while that one is off, the old one can
        // still be opened: to take charge again or to erase it.
        Section {
          objectName: "movedSection"
          visible: root.famService !== null && root.famService.hubMovedTo !== ""

          SectionHeader { visible: root.famState.movedTo !== ""; text: strings.t("moved.section") }
          BodyLabel {
            visible: root.famState.movedTo !== ""
            strength: 0.76
            text: strings.t("moved.hint").arg(root.famState.movedTo)
          }
          ActionBtn {
            objectName: "signInToHubBtn"
            visible: root.famState.movedTo !== ""
            width: parent.width
            active: true
            text: strings.t("moved.signIn").arg(root.famState.movedTo)
            onClicked: { if (root.famService.signInToHub()) root.close() }
          }
          ActionBtn {
            objectName: "openOldHubBtn"
            width: parent.width
            text: strings.t("moved.openOld")
            onClicked: { if (root.famService.openOldHub()) root.close() }
          }
        }

        // Footer actions (kid view: Parent unlock button only when locked; parent view: clean Refresh button)
        ActionBtn {
          visible: root.isKidView && root.famState.daemonReachable && !root.famState.allowed
          active: true
          text: strings.t("pin.open")
          onClicked: root.openParentUnlock()
        }
        ActionBtn {
          visible: !root.isKidView
          text: strings.t("action.refresh")
          onClicked: {
            if (root.famService) {
              root.famService.refresh()
              if (root.famState.isAdmin) root.famService.refreshSetup()
            }
          }
        }

        Item {
          visible: root.pluginVersion !== "" || (root.isKidView && root.famState.daemonReachable && root.famState.allowed)
          width: parent.width
          implicitHeight: Math.max(parentUnlockLink.implicitHeight, versionFooterText.implicitHeight)

          Txt {
            id: parentUnlockLink
            visible: root.isKidView && root.famState.daemonReachable && root.famState.allowed
            anchors.left: parent.left
            anchors.verticalCenter: parent.verticalCenter
            text: strings.t("pin.open")
            strength: parentUnlockArea.containsMouse ? 0.95 : 0.62

            MouseArea {
              id: parentUnlockArea
              anchors.fill: parent
              hoverEnabled: true
              cursorShape: Qt.PointingHandCursor
              onClicked: root.openParentUnlock()
            }
          }

          Txt {
            id: versionFooterText
            visible: root.footerVersionLabel !== ""
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            strength: 0.58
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

  component Section: Column {
    width: parent ? parent.width : 0
    spacing: Style.space(8)
  }

  component ButtonRow: Row {
    width: parent ? parent.width : 0
    spacing: Style.space(6)
  }

  component ActionBtn: Ui.Button {
    width: parent ? parent.width : 0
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

  // `tint` can be a theme colour that isn't meant for text, and a lower `strength` makes text fainter. It stays readable.
  component Txt: Text {
    property color tint: root.panelForeground
    property real strength: 1
    textFormat: Text.PlainText
    color: Model.readable(tint, strength, root.panelForeground, root.panelSurfaces)
    font.family: root.uiFont
    font.pixelSize: Style.font.bodySmall
  }

  component BodyLabel: Txt {
    width: parent ? parent.width : 0
    wrapMode: Text.WordWrap
  }

  component Card: Rectangle {
    property color tint: root.panelAccent
    property real fill: 0.12
    property real edge: 0.45
    property int padding: Style.space(16)
    property alias spacing: cardColumn.spacing
    default property alias content: cardColumn.data
    width: parent ? parent.width : 0
    implicitHeight: cardColumn.implicitHeight + padding
    radius: Style.cornerRadius
    color: Qt.alpha(tint, fill)
    border.width: Style.normalBorderWidth
    border.color: Qt.alpha(tint, edge)

    Column {
      id: cardColumn
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      anchors.margins: Style.space(8)
      spacing: Style.space(6)
    }
  }

  component AccentBanner: Card {
    property alias text: bannerLabel.text
    fill: 0.16
    edge: 0.5
    padding: Style.space(12)
    BodyLabel { id: bannerLabel; font.bold: true }
  }

  component InfoRow: Item {
    property alias label: labelText.text
    property alias labelColor: labelText.tint
    property alias labelOpacity: labelText.strength
    property alias labelBold: labelText.font.bold
    property int labelIndent: 0
    property alias value: valueText.text
    property alias valueColor: valueText.tint
    property alias valueOpacity: valueText.strength
    property alias valueBold: valueText.font.bold
    property alias detail: detailText.text // A quieter second line.
    readonly property real detailHeight: detail !== "" ? detailText.implicitHeight : 0
    property int inset: 0
    property int pad: 0
    width: parent ? parent.width : 0
    implicitHeight: Math.max(labelText.implicitHeight, valueText.implicitHeight) + detailHeight + pad

    Txt {
      id: labelText
      elide: Text.ElideRight
      strength: 0.65
      anchors.left: parent.left
      anchors.leftMargin: parent.inset + parent.labelIndent
      anchors.right: valueText.left
      anchors.rightMargin: Style.space(8)
      anchors.verticalCenter: parent.verticalCenter
      anchors.verticalCenterOffset: -Math.floor(parent.detailHeight / 2)
    }

    Txt {
      id: valueText
      anchors.right: parent.right
      anchors.rightMargin: parent.inset
      anchors.verticalCenter: labelText.verticalCenter
    }

    Txt {
      id: detailText
      visible: text !== ""
      elide: Text.ElideRight
      strength: 0.55
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.leftMargin: parent.inset
      anchors.rightMargin: parent.inset
      anchors.top: labelText.bottom
    }
  }

  // An InfoRow that lights up under the pointer and does something when clicked.
  component TapRow: InfoRow {
    id: tapRow
    property alias current: tapSurface.current
    property bool canTap: true
    signal tapped()
    inset: Style.space(4)
    pad: Style.space(8)

    Ui.CursorSurface {
      id: tapSurface
      z: -1
      anchors.fill: parent
      foreground: root.panelForeground
      accent: root.panelAccent
      hasCursor: tapRow.canTap && tapArea.containsMouse
    }

    MouseArea {
      id: tapArea
      anchors.fill: parent
      enabled: tapRow.canTap
      hoverEnabled: tapRow.canTap
      cursorShape: tapRow.canTap ? Qt.PointingHandCursor : Qt.ArrowCursor
      onClicked: tapRow.tapped()
    }
  }
}
