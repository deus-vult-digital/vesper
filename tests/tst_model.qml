import QtQuick
import QtTest
import "../lib/Model.js" as Model

TestCase {
  name: "VesperModelTests"

  function statusJson(payload) {
    return JSON.stringify({ type: "ok", data: { kind: "status", payload: payload } })
  }

  function status(payload) { return Model.parseStatusResponse(statusJson(payload)) }

  // The hint as "key argument", so a test sees both.
  function requestBlockHint(state) {
    return Model.requestBlockHint(state, { t: key => key.startsWith("request.cooldown") ? key + " %1" : key })
  }

  function test_sanitizePlainText_strips_markup_and_controls() {
    var dirty = "<b>Hi</b> <img src=\"https://example.invalid/t\">\n\tWorld"
    var clean = Model.sanitizePlainText(dirty, 120)
    compare(clean.indexOf("<"), -1)
    compare(clean.indexOf(">"), -1)
    compare(clean.indexOf("\n"), -1)
    verify(clean.indexOf("Hi") !== -1)
    verify(clean.indexOf("World") !== -1)

    var clipped = Model.sanitizePlainText("abcdefghij", 6)
    compare(clipped.length, 6)
  }

  function test_parseStatusResponse_managed_child() {
    var payload = statusJson({
      managed: true,
      children: [
        {
          child: { username: "alex", display_name: "<b>Alex</b>" },
          online: true,
          session_locked: false,
          idle: false,
          pending_requests: 2,
          remote_enabled: true,
          active_remote_session: {
            child_uid: 1001,
            username: "alex",
            guardian_name: "<b>Dad</b>",
            peer: "100.64.0.2",
            started_at: "2026-12-06T12:00:00Z"
          },
          access: {
            allowed: true,
            active_secs_today: 3600,
            daily_limit_secs: 7200,
            bonus_secs_today: 1800,
            remaining_secs: 270,
            warning_level: "five_min",
            lock_reason: null,
            next_allowed: null
          }
        }
      ]
    })
    var st = Model.parseStatusResponse(payload)
    verify(st.daemonReachable)
    verify(st.managed)
    verify(st.allowed)
    compare(st.displayName, "bAlex/b")
    compare(st.pendingRequests, 2)
    compare(st.warningLevel, "five_min")
    verify(st.remoteEnabled)
    verify(st.remoteViewing)
    compare(st.remoteGuardianName, "bDad/b")
    verify(Model.isUrgentState(st))
    compare(Model.formatDurationCompact(st.remainingSecs), "5m")
    fuzzyCompare(Model.progressFraction(st.activeSecsToday, st.dailyLimitSecs, st.bonusSecsToday), 0.4, 0.001)
  }

  function test_parseOverlayPayload_defensive() {
    var bad = Model.parseOverlayPayload("{invalid")
    compare(bad.mode, "status")
    compare(bad.enforced, false)

    var good = Model.parseOverlayPayload(JSON.stringify({
      mode: "lock",
      reason: "outside_allowed_hours",
      message: "<i>Downtime</i> until 07:00",
      graceSecs: 9999,
      enforced: true
    }))
    compare(good.mode, "lock")
    compare(good.reason, "outside_allowed_hours")
    compare(good.message, "iDowntime/i until 07:00")
    compare(good.graceSecs, 300)
    compare(good.enforced, true)
    compare(good.logsOut, false)
  }

  function test_pin_and_event_parsing() {
    verify(Model.validatePinInput("482910"))
    verify(!Model.validatePinInput("12"))
    verify(!Model.validatePinInput("12 34"))

    var evt = Model.parseEventLine(JSON.stringify({
      event: "lock_overlay",
      child_uid: 1001,
      username: "alex",
      reason: "daily_limit_reached",
      grace_secs: 15,
      logs_out: true,
      message: "Daily limit reached."
    }))
    verify(evt !== null)
    compare(evt.event, "lock_overlay")
    compare(evt.graceSecs, 15)
    compare(evt.logsOut, true)

    var appEvt = Model.parseEventLine(JSON.stringify({
      event: "app_blocked",
      child_uid: 1001,
      username: "alex",
      app_key: "steam:1091500",
      app_label: "<b>Space Adventure</b>",
      reason: "Daily limit reached",
      message: "Daily limit reached for Space Adventure."
    }))
    verify(appEvt !== null)
    compare(appEvt.event, "app_blocked")
    compare(appEvt.appKey, "steam:1091500")
    compare(appEvt.appLabel, "bSpace Adventure/b")

    var appOverlay = Model.parseOverlayPayload(JSON.stringify({
      mode: "app_blocked",
      appKey: "steam:1091500",
      appLabel: "Space Adventure",
      message: "Limit reached",
      enforced: false
    }))
    compare(appOverlay.mode, "app_blocked")
    compare(appOverlay.appKey, "steam:1091500")

    var remoteEvt = Model.parseEventLine(JSON.stringify({
      event: "remote_session_changed",
      child_uid: 1001,
      username: "alex",
      active: true,
      guardian_name: "<i>Mom</i>",
      peer: "100.64.0.9"
    }))
    verify(remoteEvt !== null)
    compare(remoteEvt.event, "remote_session_changed")
    compare(remoteEvt.childUid, 1001)
    compare(remoteEvt.username, "alex")
    compare(remoteEvt.active, true)
    compare(remoteEvt.guardianName, "iMom/i")

    var barCfg = {
      layout: {
        right: [
          { id: "omarchy.tray" },
          { id: "dev.deusvult.vesper", refreshSeconds: 60 }
        ]
      }
    }
    var extracted = Model.extractBarSettings(barCfg, "dev.deusvult.vesper")
    compare(extracted.refreshSeconds, 60)
  }

  function test_setup_response_and_url_validation() {
    verify(Model.isSafeHttpsUrl("https://family-host.example.ts.net:8443"))
    verify(!Model.isSafeHttpsUrl("http://insecure.example"))
    verify(!Model.isSafeHttpsUrl("javascript:alert(1)"))
    verify(!Model.isSafeHttpsUrl("https://host.ts.net/a b"))

    var raw = JSON.stringify({
      type: "ok",
      data: {
        kind: "setup_status",
        payload: {
          owner: {
            username: "guardian",
            uid: 1000,
            display_name: "Primary Guardian",
            tailscale_login: "guardian@example.com"
          },
          pin_configured: true,
          child_count: 2,
          tailscale: {
            installed: true,
            running: true,
            dns_name: "family-host.example.ts.net",
            serve_active: true,
            serve_port: 8443,
            serve_url: "https://family-host.example.ts.net:8443"
          },
          web_access: {
            lan_enabled: true
          },
          pam: {
            installed: true
          },
          pair_code: {
            eligible: true,
            code: "482-917",
            expires_in_secs: 840
          }
        }
      }
    })
    var st = Model.parseSetupResponse(raw)
    verify(st.loaded)
    verify(st.ownerClaimed)
    compare(st.ownerUsername, "guardian")
    compare(st.ownerDisplayName, "Primary Guardian")
    verify(st.pinConfigured)
    compare(st.childCount, 2)
    verify(st.serveActive)
    compare(st.servePort, 8443)
    compare(st.serveUrl, "https://family-host.example.ts.net:8443")
    verify(st.lanEnabled)
    verify(st.pamInstalled)
    verify(st.pairEligible)
    compare(st.pairCode, "482-917")
    compare(st.pairHub, "")
    verify(!st.pairSearching)

    var found = JSON.parse(raw)
    found.data.payload.pair_code = { eligible: true, searching: false, discovered_hubs: ["study (upstairs) (Tailscale)", "study (upstairs) (Home Wi-Fi)"] }
    compare(Model.parseSetupResponse(JSON.stringify(found)).pairHub, "study (upstairs)")
    found.data.payload.pair_code = { eligible: true, searching: true, discovered_hubs: [] }
    verify(Model.parseSetupResponse(JSON.stringify(found)).pairSearching)
  }

  function test_focus_mode_and_family_lock_parsing() {
    var raw = statusJson({
      managed: true,
      is_admin: false,
      caller_is_child: true,
      children: [
        {
          child: { username: "alex", display_name: "Alex", uid: 1001, enabled: true },
          online: true,
          session_locked: false,
          idle: false,
          pending_requests: 0,
          access: {
            allowed: true,
            active_secs_today: 1800,
            daily_limit_secs: 7200,
            bonus_secs_today: 0,
            remaining_secs: 5400,
            warning_level: "none",
            lock_reason: null
          },
          focus_mode: {
            active: true,
            pause_budget: true,
            reason: "<b>Homework</b>"
          }
        },
        {
          child: { username: "maya", display_name: "Maya", uid: 1002, enabled: true },
          online: false,
          pending_requests: 0,
          access: {
            allowed: false,
            active_secs_today: 0,
            lock_reason: "manual_lock"
          },
          lock_devices: [{ device_name: "maya-pc", online: true, done: false, reports: true }]
        }
      ]
    })
    var parsed = Model.parseStatusResponse(raw)
    verify(parsed.children[1].lockPending)
    verify(!parsed.children[0].lockPending)
    verify(!Model.isLockPending([{ online: true, done: true }, { online: false, done: false }]))
    verify(Model.isLockPending([{ online: true, done: false }, { online: false, done: true }]))
    verify(parsed.focusActive)
    verify(parsed.focusPauseBudget)
    compare(parsed.focusReason, "bHomework/b")
    verify(parsed.anyLocked)
  }

  function test_parent_bar_is_calm_when_kid_out_of_time() {
    var rawOut = statusJson({
      daemon_version: "0.10.7",
      managed: true,
      is_admin: true,
      caller_is_child: false,
      children: [
        {
          child: { username: "alex", display_name: "Alex", uid: 1001, enabled: true },
          online: false,
          session_locked: false,
          idle: false,
          pending_requests: 0,
          access: {
            allowed: false,
            active_secs_today: 7200,
            daily_limit_secs: 7200,
            bonus_secs_today: 0,
            remaining_secs: 0,
            warning_level: "locked",
            lock_reason: "daily_limit_reached"
          }
        },
        {
          child: { username: "maya", display_name: "Maya", uid: 1002, enabled: true },
          online: true,
          session_locked: false,
          idle: false,
          pending_requests: 0,
          access: {
            allowed: true,
            active_secs_today: 1800,
            daily_limit_secs: 7200,
            bonus_secs_today: 0,
            remaining_secs: 5400,
            warning_level: "none",
            lock_reason: null,
            limited_by_window: true,
            window_ends_at: "20:30"
          }
        }
      ]
    })
    var st = Model.parseStatusResponse(rawOut)
    compare(st.daemonVersion, "0.10.7")
    verify(Model.isParentView(st))
    // Kid is out of time, so kid urgency would be true, but parent bar stays calm.
    verify(Model.isUrgentState(st))
    verify(!Model.parentBarActive(st))
    compare(st.children.length, 2)
    compare(st.activeCount, 1)
    compare(st.children[0].displayName, "Alex")
    verify(!st.children[0].allowed)
    compare(st.children[1].displayName, "Maya")
    verify(st.children[1].allowed)
    verify(st.children[1].limitedByWindow)
    compare(st.children[1].windowEndsAt, "20:30")

    // When a child sends a time request, the parent bar highlights so the parent notices.
    var rawReq = rawOut.replace('"pending_requests":0', '"pending_requests":1')
    var stReq = Model.parseStatusResponse(rawReq)
    verify(Model.isParentView(stReq))
    compare(stReq.pendingRequests, 1)
    verify(Model.parentBarActive(stReq))

    // Child view is never treated as parent view.
    var rawKid = rawOut.replace('"is_admin":true,"caller_is_child":false', '"is_admin":false,"caller_is_child":true')
    var stKid = Model.parseStatusResponse(rawKid)
    verify(!Model.isParentView(stKid))
  }

  function test_pending_requests_parsing_and_validation() {
    verify(Model.isValidRequestId("req-abc_123"))
    verify(!Model.isValidRequestId(""))
    verify(!Model.isValidRequestId("../bad id"))

    var rawStatus = statusJson({
      daemon_version: "0.10.8",
      managed: true,
      is_admin: true,
      caller_is_child: false,
      children: [
        {
          child: { username: "alex", display_name: "Alex", uid: 1001, enabled: true },
          online: true,
          pending_requests: 1,
          access: { allowed: false, active_secs_today: 7200, daily_limit_secs: 7200, bonus_secs_today: 0, remaining_secs: 0, warning_level: "locked", lock_reason: "daily_limit_reached" }
        }
      ],
      pending_requests: [
        {
          id: "req-123",
          username: "alex",
          kind: "more_time",
          requested_mins: 30,
          note: "<b>Finishing level</b>",
          status: "pending"
        },
        {
          id: "bad id with spaces",
          username: "alex",
          kind: "more_time",
          requested_mins: 15,
          status: "pending"
        }
      ]
    })
    var st = Model.parseStatusResponse(rawStatus)
    compare(st.pendingRequests, 1)
    compare(st.pendingRequestItems.length, 1)
    compare(st.pendingRequestItems[0].id, "req-123")
    compare(st.pendingRequestItems[0].displayName, "Alex")
    compare(st.pendingRequestItems[0].requestedMins, 30)
    compare(st.pendingRequestItems[0].note, "bFinishing level/b")

    var evt = Model.parseEventLine(JSON.stringify({
      event: "request_created",
      request: { id: "req-789", username: "alex", kind: "more_time", requested_mins: 15, note: "Please!" }
    }))
    compare(evt.event, "request_created")
    compare(evt.username, "alex")
    compare(evt.requestId, "req-789")
    compare(evt.requestMins, 15)
    compare(evt.requestNote, "Please!")
  }

  function test_needs_plugin_reload_semver() {
    verify(Model.needsPluginReload("0.10.9", "0.10.10"))
    verify(Model.needsPluginReload("0.9.2", "0.10.0"))
    verify(Model.needsPluginReload("0.10.10", "1.0.0"))
    verify(!Model.needsPluginReload("0.10.10", "0.10.10"))
    verify(!Model.needsPluginReload("0.10.10", "0.10.9"))
    verify(!Model.needsPluginReload("", "0.10.10"))
    verify(!Model.needsPluginReload("0.10.10", ""))
  }

  function test_plugin_update_state_distinguishes_reload_vs_outdated_disk_files() {
    compare(Model.parseManifestVersion('{"version":"0.12.0"}'), "0.12.0")
    compare(Model.parseManifestVersion('{"version":" 0.12.1 "}'), "0.12.1")
    compare(Model.parseManifestVersion('not json'), "")
    compare(Model.parseManifestVersion('{}'), "")

    // Normal pacman upgrade through symlink: disk is already 0.12.0, shell holds 0.11.1
    compare(Model.pluginUpdateState("0.11.1", "0.12.0", "0.12.0"), "reload_shell")
    // Stale checkout or copied plugin: disk is still 0.11.1 while daemon is 0.12.0
    compare(Model.pluginUpdateState("0.11.1", "0.11.1", "0.12.0"), "update_plugin")
    // Everything up to date after shell restart
    compare(Model.pluginUpdateState("0.12.0", "0.12.0", "0.12.0"), "none")
    // Dev plugin ahead of daemon
    compare(Model.pluginUpdateState("0.12.1", "0.12.1", "0.12.0"), "none")
    // Disk manifest bumped ahead of both loaded and daemon
    compare(Model.pluginUpdateState("0.12.0", "0.12.1", "0.12.0"), "reload_shell")
    // Fallback when disk manifest is unreadable
    compare(Model.pluginUpdateState("0.11.1", "", "0.12.0"), "reload_shell")
    compare(Model.pluginUpdateState("0.12.0", "", "0.12.0"), "none")
  }

  function test_unlimited_daytime_and_app_limits_parsing() {
    var payload = statusJson({
      managed: true,
      is_admin: false,
      caller_is_child: true,
      children: [
        {
          child: { username: "sam", display_name: "Sam", uid: 1004, enabled: true },
          online: true,
          session_locked: false,
          idle: false,
          pending_requests: 0,
          access: {
            allowed: true,
            active_secs_today: 7200,
            daily_limit_secs: null,
            bonus_secs_today: 0,
            remaining_secs: 28800,
            warning_level: "none",
            lock_reason: null,
            next_allowed: null,
            limited_by_window: true,
            window_ends_at: "20:30"
          },
          active_app_limits: [
            {
              label: "All Games",
              match_type: "category",
              match_value: "games",
              action: "block",
              used_secs_today: 0,
              daily_limit_secs: null,
              remaining_secs: 0,
              allowed_now: false,
              reason: "All Games is blocked by parent policy."
            },
            {
              label: "Web Browsers",
              match_type: "category",
              match_value: "browsers",
              action: "limit",
              used_secs_today: 1200,
              daily_limit_secs: 3600,
              remaining_secs: 2400,
              allowed_now: true
            },
            {
              label: "Fun time",
              match_type: "category",
              match_value: "fun-time",
              action: "limit",
              used_secs_today: 3600,
              daily_limit_secs: 3600,
              remaining_secs: 0,
              allowed_now: false,
              members: ["Discord", "youtube.com"]
            }
          ],
          active_web_rules_count: 7
        }
      ]
    })
    var st = Model.parseStatusResponse(payload)
    verify(Model.isUnlimitedDaytime(st))
    compare(st.dailyLimitSecs, -1)
    compare(st.remainingSecs, 28800)
    verify(st.limitedByWindow)
    compare(st.windowEndsAt, "20:30")
    // More than 2 hours before bedtime -> calm shield without noisy multi-hour bar countdown
    compare(Model.kidBarRemainingLabel(st), "")
    verify(Model.canRequestGeneralTime(st))
    compare(Model.generalRequestKind(st), "downtime-bypass")
    compare(st.activeAppLimits.length, 3)
    compare(st.activeAppLimits[2].members, "Discord, youtube.com")
    compare(Model.appLimitTargetKey(st.activeAppLimits[2]), "category:fun-time")
    compare(st.activeAppLimits[0].label, "All Games")
    compare(st.activeAppLimits[0].allowedNow, false)
    compare(st.activeAppLimits[1].remainingSecs, 2400)
    compare(st.activeWebRulesCount, 7)
    compare(st.children[0].dailyLimitSecs, -1)
    compare(st.children[0].activeAppLimitsCount, 3)
    compare(st.children[0].activeWebRulesCount, 7)

    // Within 2 hours of bedtime -> bar shows countdown
    var nearBed = Object.assign({}, st, { remainingSecs: 5400 })
    compare(Model.kidBarRemainingLabel(nearBed), "1h 30m")

    // Truly 24/7 unlimited (no cap, no bedtime window) -> hides general time request buttons
    var noCapNoBed = Object.assign({}, st, { limitedByWindow: false, remainingSecs: -1, windowEndsAt: "" })
    verify(!Model.canRequestGeneralTime(noCapNoBed))
    compare(Model.kidBarRemainingLabel(noCapNoBed), "")

    // Standard capped child -> bar shows remaining and request kind is more-time
    var capped = Object.assign({}, st, { dailyLimitSecs: 7200, remainingSecs: 5400, limitedByWindow: false })
    verify(!Model.isUnlimitedDaytime(capped))
    compare(Model.kidBarRemainingLabel(capped), "1h 30m")
    compare(Model.generalRequestKind(capped), "more-time")
  }

  function test_app_target_keys_labels_and_proactive_request_payload() {
    compare(Model.appLimitTargetKey({ matchType: "category", matchValue: "games" }), "category:games")
    compare(Model.appLimitTargetKey({ matchType: "steam_app_id", matchValue: "413150" }), "steam:413150")
    compare(Model.appLimitTargetKey({ matchType: "flatpak", matchValue: "org.vinegarhq.Sober" }), "flatpak:org.vinegarhq.Sober")
    compare(Model.appLimitTargetKey({ matchType: "desktop_id", matchValue: "com.discordapp.Discord.desktop" }), "desktop:com.discordapp.Discord")
    compare(Model.appLimitTargetKey({ matchType: "binary", matchValue: "Steam" }), "bin:steam")
    compare(Model.appLimitTargetKey({ matchType: "android_package", matchValue: "com.roblox.client" }), "android:com.roblox.client")
    compare(Model.appLimitTargetKey({ matchType: "android_package", matchValue: "android:com.roblox.client" }), "android:com.roblox.client")
    compare(Model.appLimitTargetKey({ matchType: "apple_bundle_id", matchValue: "com.burbn.instagram" }), "ios:com.burbn.instagram")

    compare(Model.formatAppTarget("category:games"), "All Games")
    compare(Model.formatAppTarget("category:fun-time"), "Fun time")
    compare(Model.formatAppTarget("category:chat"), "Chat & Social Apps")
    compare(Model.formatAppTarget("flatpak:org.vinegarhq.Sober"), "Sober")
    compare(Model.formatAppTarget("bin:steam"), "Steam")
    compare(Model.formatAppTarget("steam:413150"), "Steam Game #413150")
    compare(Model.formatAppTarget("android:com.roblox.client"), "Client")
    compare(Model.formatAppTarget("ios:com.burbn.instagram"), "Instagram")

    var gameStatus = status({
      is_admin: false,
      caller_is_child: true,
      children: [{
        child: { uid: 1001, username: "sam", display_name: "Sam", enabled: true },
        online: true,
        access: { allowed: true, active_secs_today: 1800, daily_limit_secs: null, remaining_secs: 14400, limited_by_window: true, window_ends_at: "20:30" },
        requestable_games: [
          { app_key: "steam:413150", label: "Stardew Valley", source: "steam", allowed_now: true, remaining_secs: 1500 },
          { app_key: "flatpak:org.vinegarhq.Sober", label: "Sober", source: "flatpak", allowed_now: false, remaining_secs: 0 }
        ]
      }]
    })
    compare(gameStatus.requestableGames.length, 2)
    compare(gameStatus.requestableGames[0].label, "Stardew Valley")
    verify(gameStatus.requestableGames[0].allowedNow)
    compare(gameStatus.requestableGames[0].remainingSecs, 1500)
    compare(gameStatus.requestableGames[1].appKey, "flatpak:org.vinegarhq.Sober")
    verify(!gameStatus.requestableGames[1].allowedNow)
    // State-aware label lookup resolves steam:413150 to "Stardew Valley" for parent bar popout & notifications
    compare(Model.formatAppTarget("steam:413150", gameStatus), "Stardew Valley")

    var payload = Model.parseOverlayPayload(JSON.stringify({
      mode: "request",
      appKey: "category:games",
      appLabel: "All Games",
      targetUser: "sam",
      message: "All Games is blocked by parent policy.",
      enforced: false
    }))
    compare(payload.mode, "request")
    compare(payload.appKey, "category:games")
    compare(payload.appLabel, "All Games")
    compare(payload.targetUser, "sam")
    verify(!payload.enforced)
  }

  function test_request_eligibility_parsing_and_block_helpers() {
    var baseChild = {
      child: { uid: 1001, username: "alex", display_name: "Alex", enabled: true },
      online: true,
      session_locked: false,
      idle: false,
      pending_requests: 0,
      access: {
        allowed: true,
        active_secs_today: 1800,
        daily_limit_secs: 3600,
        bonus_secs_today: 0,
        remaining_secs: 1800,
        warning_level: "none",
        lock_reason: null
      }
    }

    function parseWith(childPatch, isAdmin, callerIsChild) {
      return status({
        managed: true,
        is_admin: isAdmin,
        caller_is_child: callerIsChild,
        children: [Object.assign({}, baseChild, childPatch)]
      })
    }

    // Eligible by default
    var okSt = parseWith({ request_eligibility: { allowed: true, wait_secs: 0 } }, false, true)
    verify(okSt.requestAllowed)
    verify(!Model.isRequestBlocked(okSt))
    compare(okSt.requestBlockReason, "")
    compare(okSt.requestWaitSecs, 0)
    compare(requestBlockHint(okSt), "")

    // Pending request blocks kid
    var pendSt = parseWith({
      pending_requests: 1,
      request_eligibility: {
        allowed: false,
        reason: "pending_request",
        wait_secs: 0,
        active_kind: "more_time",
        message: "A time request is already pending parent approval."
      }
    }, false, true)
    verify(!pendSt.requestAllowed)
    verify(Model.isRequestBlocked(pendSt))
    compare(pendSt.requestBlockReason, "pending_request")
    compare(pendSt.requestActiveKind, "more_time")
    compare(requestBlockHint(pendSt), "request.pendingNotice")

    // Wall-clock approved cooldown (e.g. UnlockApp / DowntimeBypass)
    var wallSt = parseWith({
      pending_requests: 0,
      request_eligibility: {
        allowed: false,
        reason: "approved_cooldown",
        wait_secs: 1200,
        retry_at: "2026-12-19T20:20:00Z",
        grant_expires_at: "2026-12-19T20:30:00Z",
        active_kind: "unlock_app",
        active_target: "steam:413150",
        message: "<b>You can request again in 20m</b>"
      }
    }, false, true)
    verify(!wallSt.requestAllowed)
    verify(Model.isRequestBlocked(wallSt))
    compare(wallSt.requestBlockReason, "approved_cooldown")
    compare(wallSt.requestWaitSecs, 1200)
    compare(wallSt.requestRetryAt, "2026-12-19T20:20:00Z")
    compare(wallSt.requestGrantExpiresAt, "2026-12-19T20:30:00Z")
    compare(wallSt.requestActiveTarget, "steam:413150")
    compare(wallSt.requestBlockMessage, "bYou can request again in 20m/b")
    compare(requestBlockHint(wallSt), "request.cooldownWait 20m")

    // Usage-based screen-time cooldown (retry_at null)
    var usageSt = parseWith({
      pending_requests: 0,
      request_eligibility: {
        allowed: false,
        reason: "approved_cooldown",
        wait_secs: 900,
        retry_at: null,
        grant_expires_at: null,
        active_kind: "more_time"
      }
    }, false, true)
    verify(Model.isRequestBlocked(usageSt))
    compare(usageSt.requestWaitSecs, 900)
    compare(usageSt.requestRetryAt, "")
    compare(requestBlockHint(usageSt), "request.cooldownScreenTime 15m")

    // Legacy daemon without request_eligibility falls back to pending_requests > 0
    var legacyPend = parseWith({ pending_requests: 1 }, false, true)
    verify(!legacyPend.requestAllowed)
    verify(Model.isRequestBlocked(legacyPend))
    compare(legacyPend.requestBlockReason, "pending_request")

    // Parent view is never blocked by child request rate limits
    var parentSt = parseWith({
      pending_requests: 1,
      request_eligibility: { allowed: false, reason: "approved_cooldown", wait_secs: 1200 }
    }, true, false)
    verify(Model.isParentView(parentSt))
    verify(!Model.isRequestBlocked(parentSt))
  }

  function test_upstream_release_parsing_and_parent_bar_indicator() {
    // Admin receives upstream update -> hasUpstreamUpdate + parentBarActive true
    var adminUpd = status({
      managed: false,
      is_admin: true,
      caller_is_child: false,
      daemon_version: "0.14.0",
      children: [],
      pending_requests: [],
      release: {
        current_version: "0.14.0",
        latest_version: "0.15.0",
        update_available: true,
        source: "pkg.deusvult.dev",
        release_url: "https://github.com/deus-vult-digital/vesper/releases/tag/v0.15.0"
      }
    })
    verify(Model.hasUpstreamUpdate(adminUpd))
    verify(Model.parentBarActive(adminUpd))
    compare(adminUpd.releaseLatestVersion, "0.15.0")
    compare(adminUpd.releaseSource, "pkg.deusvult.dev")
    compare(adminUpd.releaseUrl, "https://github.com/deus-vult-digital/vesper/releases/tag/v0.15.0")

    // Same or older version is rejected even if update_available flag is erroneously true
    var sameVer = status({
      managed: false,
      is_admin: true,
      caller_is_child: false,
      daemon_version: "0.14.0",
      children: [],
      release: {
        current_version: "0.14.0",
        latest_version: "0.14.0",
        update_available: true,
        source: "pkg.deusvult.dev"
      }
    })
    verify(!Model.hasUpstreamUpdate(sameVer))
    verify(!Model.parentBarActive(sameVer))

    // Child caller never surfaces upstream release updates even if payload includes one
    var kidPayload = status({
      managed: true,
      is_admin: true,
      caller_is_child: true,
      daemon_version: "0.14.0",
      children: [],
      release: {
        current_version: "0.14.0",
        latest_version: "0.15.0",
        update_available: true,
        source: "pkg.deusvult.dev"
      }
    })
    verify(!Model.hasUpstreamUpdate(kidPayload))
    compare(kidPayload.releaseLatestVersion, "")

    // release_checked event parses cleanly
    var relEvt = Model.parseEventLine(JSON.stringify({
      event: "release_checked",
      latest_version: "0.15.0",
      update_available: true
    }))
    verify(relEvt !== null)
    compare(relEvt.event, "release_checked")
    compare(relEvt.latestVersion, "0.15.0")
    compare(relEvt.updateAvailable, true)
  }

  function test_large_and_incomplete_status_replies() {
    var games = []
    for (var i = 0; i < 1000; i++) games.push({ app_key: "steam:" + i, label: "A game with quite a long name, number " + i, allowed_now: true })
    var raw = JSON.stringify({ type: "ok", data: { kind: "status", payload: { is_admin: true, children: [null, { child: { username: "alex" }, requestable_games: games }] } } })
    verify(raw.length > 65536)
    var st = Model.parseStatusResponse(raw)
    compare(st.daemonReachable, true)
    compare(st.children[0].username, "alex")
  }

  function test_local_ai_summary_and_event_parsing() {
    var kidStatus = status({
      managed: true,
      is_admin: false,
      caller_is_child: true,
      local_ai_published: true,
      children: [{
        child: { uid: 1001, username: "alex", display_name: "Alex" },
        online: true,
        session_locked: false,
        idle: false,
        access: { allowed: true, active_secs_today: 600, daily_limit_secs: 7200, remaining_secs: 6600 },
        active_grants: [],
        pending_requests: 0,
        local_ai: {
          enabled: true,
          host: "dad-spark",
          dns: "dad-spark.tail1234.ts.net",
          revision: 4,
          preferred_harness: "omp",
          omp_auto_approve: false,
          models: [
            { recipe: "qwen3.8-27b-gufo", name: "Qwen3.8 27B", vendor: "qwen", unit: "active", ctx: 131072 },
            { recipe: "inkling-2-mini", name: "Inkling 2 Mini", vendor: "thinking-machines", unit: "inactive", ctx: 262144 }
          ]
        }
      }]
    })
    // Child status never exposes localAiPublished (parent-only Hub flag).
    compare(kidStatus.localAiPublished, false)
    compare(kidStatus.localAi.enabled, true)
    compare(kidStatus.localAi.host, "dad-spark")
    compare(kidStatus.localAi.revision, 4)
    compare(kidStatus.localAi.preferredHarness, "omp")
    compare(kidStatus.localAi.ompAutoApprove, false)
    compare(kidStatus.localAi.models.length, 2)
    compare(kidStatus.localAi.models[0].active, true)
    compare(kidStatus.localAi.models[1].active, false)

    var aiEvt = Model.parseEventLine(JSON.stringify({
      event: "local_ai_changed",
      child_uid: 1001,
      username: "alex",
      revision: 5
    }))
    verify(aiEvt !== null)
    compare(aiEvt.event, "local_ai_changed")
    compare(aiEvt.childUid, 1001)
    compare(aiEvt.revision, 5)
  }

  function test_child_pc_behind_a_hub_newer_than_the_last_release_check() {
    var st = Model.parseStatusResponse(JSON.stringify({
      type: "ok",
      data: { kind: "status", payload: {
        is_admin: true,
        daemon_version: "0.18.1",
        children: [],
        release: {
          current_version: "0.18.1",
          latest_version: "0.18.0",
          update_available: false,
          fleet_checked: true,
          outdated_devices: [{ device_id: "kid-1", device_name: "Kid Laptop", current_version: "0.18.0", platform: "linux", online: true, can_remote_update: true }]
        }
      } }
    }))
    compare(Model.buildUpdateSummary(st, "0.18.1", "0.18.1").titleText, "Kid Laptop behind \u00b7 v0.18.1")
    // An up-to-date household stays quiet.
    verify(!Model.buildUpdateSummary(Object.assign({}, st, { releaseOutdatedDevices: [] }), "0.18.1", "0.18.1").visible)
  }

  function test_remote_parent_tray_truthful_update_summary() {
    // 1. Remote parent PC up to date (0.16.0), remote NixOS Hub behind (0.15.2), Spoke already on 0.16.0:
    //    names Hub, confirms this PC is up to date, hides Update Now, and keeps bar calm.
    var nixHubOnly = status({
      managed: false,
      is_admin: true,
      caller_is_child: false,
      daemon_version: "0.15.2",
      client_version: "0.16.0",
      remote_hub: true,
      children: [],
      release: {
        current_version: "0.15.2",
        latest_version: "0.16.0",
        update_available: true,
        source: "pkg.deusvult.dev",
        hub_device_name: "Home Hub",
        fleet_checked: true,
        outdated_devices: [
          {
            device_id: "hub-nix",
            device_name: "Home Hub",
            current_version: "0.15.2",
            is_hub: true,
            online: true,
            platform: "linux",
            pkg_manager: "nixos",
            declarative: true,
            can_remote_update: false,
            updating: false
          }
        ]
      }
    })
    var nixSum = Model.buildUpdateSummary(nixHubOnly, "0.16.0", "0.16.0")
    verify(nixSum.visible)
    verify(!nixSum.localBehind)
    verify(!nixSum.canUpdateNow)
    verify(!nixSum.actionable)
    verify(!Model.parentBarActive(nixHubOnly, "0.16.0", "0.16.0"))
    compare(nixSum.titleText, "Home Hub behind · v0.16.0")
    verify(nixSum.summaryLine.indexOf("Home Hub") !== -1)
    verify(nixSum.summaryLine.indexOf("v0.15.2") !== -1)
    verify(nixSum.summaryLine.indexOf("NixOS") !== -1)
    compare(nixSum.detailLine, "This PC is up to date (v0.16.0).")
    var dockerHub = Object.assign({}, nixHubOnly.releaseOutdatedDevices[0], { pkgManager: "docker" })
    var dockerSum = Model.buildUpdateSummary(Object.assign({}, nixHubOnly, { releaseOutdatedDevices: [dockerHub] }), "0.16.0", "0.16.0")
    compare(dockerSum.summaryLine, "Home Hub is on v0.15.2. Update it with Docker, on its server.")
    verify(!dockerSum.canUpdateNow)
    var nixLaptop = Object.assign({}, nixHubOnly.releaseOutdatedDevices[0], { deviceId: "nix-1", deviceName: "Den Laptop", isHub: false })
    var twoSum = Model.buildUpdateSummary(Object.assign({}, nixHubOnly, { releaseOutdatedDevices: [dockerHub, nixLaptop] }), "0.16.0", "0.16.0")
    verify(twoSum.detailLine.indexOf("NixOS hosts update via system config. Update the Hub with Docker, on its server.") !== -1)

    // 2. Remote parent PC itself behind (0.15.2) while remote Hub is already up to date (0.16.0):
    //    flags this PC as behind, offers Update Now (this PC updates itself, not through the Hub),
    //    and does NOT misclassify remote Hub version as a local plugin/daemon mismatch.
    var selfBehind = status({
      managed: false,
      is_admin: true,
      caller_is_child: false,
      daemon_version: "0.16.0",
      client_version: "0.15.2",
      remote_hub: true,
      children: [],
      release: {
        current_version: "0.16.0",
        latest_version: "0.16.0",
        update_available: false,
        source: "pkg.deusvult.dev",
        hub_device_name: "Home Hub",
        fleet_checked: true,
        outdated_devices: []
      }
    })
    compare(Model.pluginUpdateState("0.15.2", "0.15.2", "0.16.0", true, "0.15.2"), "none")
    compare(Model.pluginUpdateState("0.15.2", "", "0.16.0", true, "0.15.2"), "none")
    var selfSum = Model.buildUpdateSummary(selfBehind, "0.15.2", "0.15.2")
    verify(selfSum.visible)
    verify(selfSum.localBehind)
    verify(selfSum.canUpdateNow)
    compare(selfSum.updateCount, 1)
    compare(selfSum.updatableDevices.length, 0)
    verify(selfSum.summaryLine.indexOf("updates only Vesper") !== -1)
    verify(selfSum.actionable)
    verify(Model.parentBarActive(selfBehind, "0.15.2", "0.15.2"))
    compare(selfSum.titleText, "This PC behind · v0.16.0")
    verify(selfSum.summaryLine.indexOf("v0.15.2") !== -1)
    compare(selfSum.detailLine, "Home Hub is up to date (v0.16.0).")

    // 3. Remote parent PC up to date (0.16.0), NixOS Hub behind + updatable Kid Laptop behind:
    //    offers Update Now ONLY for Kid Laptop while naming both machines.
    var mixedFleet = status({
      managed: false,
      is_admin: true,
      caller_is_child: false,
      daemon_version: "0.15.2",
      client_version: "0.16.0",
      remote_hub: true,
      children: [],
      release: {
        current_version: "0.15.2",
        latest_version: "0.16.0",
        update_available: true,
        source: "pkg.deusvult.dev",
        hub_device_name: "Home Hub",
        fleet_checked: true,
        outdated_devices: [
          {
            device_id: "hub-nix",
            device_name: "Home Hub",
            current_version: "0.15.2",
            is_hub: true,
            online: true,
            platform: "linux",
            pkg_manager: "nixos",
            declarative: true,
            can_remote_update: false,
            updating: false
          },
          {
            device_id: "kid-1",
            device_name: "Kid Laptop",
            current_version: "0.15.2",
            is_hub: false,
            online: true,
            platform: "linux",
            pkg_manager: "pacman",
            declarative: false,
            can_remote_update: true,
            updating: false
          }
        ]
      }
    })
    var mixSum = Model.buildUpdateSummary(mixedFleet, "0.16.0", "0.16.0")
    verify(mixSum.visible)
    verify(!mixSum.localBehind)
    verify(mixSum.canUpdateNow)
    verify(mixSum.actionable)
    compare(mixSum.updatableDevices.length, 1)
    compare(mixSum.updatableDevices[0].deviceName, "Kid Laptop")
    compare(mixSum.titleText, "Vesper v0.16.0 · 2 machines behind")
    verify(mixSum.summaryLine.indexOf("Home Hub (v0.15.2, NixOS)") !== -1)
    verify(mixSum.summaryLine.indexOf("Kid Laptop (v0.15.2)") !== -1)
    verify(mixSum.detailLine.indexOf("This PC is up to date (v0.16.0).") !== -1)
    verify(mixSum.detailLine.indexOf("Update Now updates Kid Laptop.") !== -1)

    // This PC behind as well: the button counts it, and the card names everything it updates.
    var bothSum = Model.buildUpdateSummary(Object.assign({}, mixedFleet, { clientVersion: "0.15.2" }), "0.15.2", "0.15.2")
    compare(bothSum.updateCount, 2)
    compare(bothSum.actionLabel, "Update 2 PCs")
    verify(bothSum.detailLine.indexOf("Update Now updates This PC, Kid Laptop.") !== -1)

    // 4. All machines on 0.16.0 -> completely hidden and calm
    var allCurrent = status({
      managed: false,
      is_admin: true,
      caller_is_child: false,
      daemon_version: "0.16.0",
      client_version: "0.16.0",
      remote_hub: true,
      children: [],
      release: {
        current_version: "0.16.0",
        latest_version: "0.16.0",
        update_available: false,
        source: "pkg.deusvult.dev",
        hub_device_name: "Home Hub",
        fleet_checked: true,
        outdated_devices: []
      }
    })
    var curSum = Model.buildUpdateSummary(allCurrent, "0.16.0", "0.16.0")
    verify(!curSum.visible)
    verify(!curSum.actionable)
    verify(!Model.parentBarActive(allCurrent, "0.16.0", "0.16.0"))
  }

  function test_a_theme_colour_changes_only_where_text_would_be_too_faint() {
    var white = Qt.rgba(1, 1, 1, 1), black = Qt.rgba(0, 0, 0, 1), grey = v => Qt.rgba(v, v, v, 1)
    // On white, grey 0x949494 has 3.03 to 1 and 0x959595 has 2.99.
    verify(Qt.colorEqual(Model.readable(grey(0x94 / 255), 1, black, [white]), "#949494"))
    var moved = Model.readable(grey(0xe0 / 255), 1, black, [white])
    verify(moved.r <= 0x94 / 255 && moved.r > 0x80 / 255, "just enough: " + moved)
    fuzzyCompare(Model.readable(black, 0.5, black, [white]).r, 0.5, 0.01, "fainter text stays fainter")
    verify(Model.readable(grey(0x94 / 255), 1, black, [white, grey(0.8)]).r < 0x80 / 255, "the darker surface counts too")
    var orange = Qt.rgba(0.92, 0.62, 0.2, 1), darker = Model.readable(orange, 1, black, [white]), lighter = Model.readable(Qt.rgba(0.4, 0.2, 0.1, 1), 1, white, [black])
    verify(darker.r < orange.r && lighter.r > 0.4, "towards the text")
    fuzzyCompare(darker.hslHue, orange.hslHue, 0.02, "a warning keeps its hue")
    fuzzyCompare(darker.hslSaturation, orange.hslSaturation, 0.05, "and stays as strong")
  }

  function test_the_desktop_watch_reads_hyprland() {
    var line = ['yes', ' DP-1 DP-2 DP-3', '[{"name": "DP-1","dpmsStatus": true},{"name": "DP-2","dpmsStatus": false},{"name": "HEADLESS-1","dpmsStatus": true}]', '{"mice": [{"address": "0x1","name": "mouse"}],\t"keyboards": [{"address": "0x2","name": "kbd","main": true}],"tablets": [],"touch": [{"address": "0x3","name": "screen"}],"switches": []}\t'].join("\t\t\t")
    var desk = Model.parseDesk(line)
    compare(desk, { active: true, locked: false, ruleIsNew: false, layout: ["DP-1", "DP-2", "HEADLESS-1"], monitors: ["DP-1", "HEADLESS-1"], real: 2, inputs: ["0x1", "0x2", "0x3"], mice: true, keyboards: true })
    compare(Model.parseDesk(line.replace('yes', 'no')).active, false)
    compare(Model.parseDesk(line + '\t\t\t\t{\t    "locked": true\t}\t').locked, true)
    compare(Model.parseDesk(line + '\t\t\t\t{\t    "locked": false\t}\t'), desk)
    var locked = Model.parseDesk(line + '\t\t\t\t{\t    "locked": true\t}\t\t\tnew')
    compare([locked.locked, locked.ruleIsNew], [true, true])
    // A Hyprland that can't tell changes nothing.
    compare(Model.parseDesk(line + '\t\t\tunknown request'), desk)
    // hyprctl sometimes answers nothing on a busy computer.
    compare(Model.parseDesk('yes\t\t\t DP-1\t\t\t'), null)
    compare(Model.parseDesk('yes\t\t\t DP-1\t\t\t[]\t\t\t{}'), null)
    var fewer = Object.assign({}, desk, { inputs: ["0x1"] })
    verify(Model.deskGained(null, desk) && Model.deskGained(fewer, desk))
    verify(!Model.deskGained(desk, desk) && !Model.deskGained(desk, fewer))
  }
}
