package dev.deusvult.vesper

import dev.deusvult.vesper.dpc.showsBrowserBlockedNotice
import dev.deusvult.vesper.model.HeartbeatApplyResultDto
import dev.deusvult.vesper.model.SpokeEnforcementStateDto
import dev.deusvult.vesper.model.VesperJson
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.vesper_core.FfiInstalledApp
import uniffi.vesper_core.VesperSpokeCore

/**
 * End-to-end JNI integration test exercising the real Rust `vesper-core` engine
 * via UniFFI bindings and host `libvesper_core.so`.
 */
class VesperSpokeCoreJniTest {

    private val sampleInstalledApps = listOf(
        FfiInstalledApp(
            packageId = "com.android.chrome",
            label = "Chrome",
            category = "browsers",
            isBrowser = true,
        ),
        FfiInstalledApp(
            packageId = "org.mozilla.firefox",
            label = "Firefox",
            category = "browsers",
            isBrowser = true,
        ),
        FfiInstalledApp(
            packageId = "com.mattermost.rn",
            label = "Mattermost",
            category = "chat",
            isBrowser = false,
        ),
        FfiInstalledApp(
            packageId = "com.duolingo",
            label = "Duolingo",
            category = null,
            isBrowser = false,
        ),
    )

    @Test
    fun browserBlockingSuspendsBrowsersWhileAllowingMattermost() {
        val core = VesperSpokeCore.openInMemory(
            deviceId = "android-test-01",
            deviceName = "Family Tablet",
            platform = "android",
            appVersion = "0.15.2",
        )
        try {
            core.configureManualPairing(
                hubUrl = "https://hub.example.ts.net:8480",
                syncToken = "test-sync-token-123",
                deviceName = "Family Tablet",
                childUsername = "leo",
            )

            // Verify heartbeat request declares platform = "android".
            val hb = core.buildHeartbeatRequest(
                installedApps = sampleInstalledApps,
                screenActive = true,
                lanIp = "192.168.1.44",
            )
            assertEquals("https://hub.example.ts.net:8480/api/sync/heartbeat", hb.endpointUrl)
            assertEquals("test-sync-token-123", hb.bearerToken)
            val hbObj = VesperJson.decodeFromString(JsonObject.serializer(), hb.bodyJson)
            assertEquals("android", hbObj["platform"]?.jsonPrimitive?.content)
            assertEquals("Family Tablet", hbObj["device_name"]?.jsonPrimitive?.content)

            // Simulate Hub SyncHeartbeatResponse with block-all-browsers rule + Private DNS hostname.
            val hubResponseJson = """
                {
                  "hub_time": "2026-12-22T15:00:00Z",
                  "parent_pin_hash": null,
                  "children": [
                    {
                      "username": "leo",
                      "display_name": "Leo",
                      "enabled": true,
                      "manual_lock_until": null,
                      "schedules": [
                        {
                          "day_mask": 127,
                          "daily_limit_mins": 120,
                          "allowed_windows": []
                        }
                      ],
                      "app_rules": [
                        {
                          "id": "rule-browsers",
                          "child_uid": 1001,
                          "label": "All Web Browsers",
                          "match_type": "category",
                          "match_value": "browsers",
                          "action": "block",
                          "daily_limit_mins": null,
                          "allowed_day_mask": null,
                          "allowed_window": null
                        }
                      ],
                      "web_policy": {
                        "enabled": true,
                        "dns_server": "1.1.1.3",
                        "dns_hostname": "family.cloudflare-dns.com",
                        "block_doh_dot": true,
                        "apply_browser_policies": true,
                        "force_safe_search": true,
                        "disable_incognito": true,
                        "disable_devtools": true,
                        "blocked_domains": ["youtube.com"],
                        "allowed_domains": []
                      },
                      "active_grants": [],
                      "other_devices_active_secs": 600,
                      "time_bank_mins": 30
                    }
                  ]
                }
            """.trimIndent()

            val applyJson = core.applyHeartbeatResponseJson(hubResponseJson, sampleInstalledApps)
            val applyResult = VesperJson.decodeFromString(HeartbeatApplyResultDto.serializer(), applyJson)
            val snap = applyResult.state

            assertTrue(snap.paired)
            assertEquals("leo", snap.boundUsername)
            assertTrue(snap.access.allowed)
            assertTrue(snap.blockAllBrowsers)
            assertEquals("family.cloudflare-dns.com", snap.webPolicy.dnsHostname)

            // Both Chrome and Firefox must be suspended; Mattermost and Duolingo must stay allowed.
            assertTrue("Chrome must be blocked", "com.android.chrome" in snap.blockedPackages)
            assertTrue("Firefox must be blocked", "org.mozilla.firefox" in snap.blockedPackages)
            assertFalse("Mattermost must stay allowed", "com.mattermost.rn" in snap.blockedPackages)
            assertFalse("Duolingo must stay allowed", "com.duolingo" in snap.blockedPackages)

            assertTrue(showsBrowserBlockedNotice(snap))

            // A rule allowing Chrome wins over "block all browsers", so links can open there.
            val allowChrome = """{"id": "rule-chrome", "child_uid": 1001, "label": "Chrome", "match_type": "android_package",
                "match_value": "com.android.chrome", "action": "allow", "daily_limit_mins": null,
                "allowed_day_mask": null, "allowed_window": null},"""
            val withChrome = VesperJson.decodeFromString(
                HeartbeatApplyResultDto.serializer(),
                core.applyHeartbeatResponseJson(
                    hubResponseJson.replace("\"app_rules\": [", "\"app_rules\": [$allowChrome"),
                    sampleInstalledApps,
                ),
            ).state
            assertTrue(withChrome.blockAllBrowsers)
            assertEquals(listOf("org.mozilla.firefox"), withChrome.blockedPackages)
            assertFalse(showsBrowserBlockedNotice(withChrome))

            // Record 60s of Mattermost usage and verify per-app + pooled tracking increments.
            val tickedJson = core.recordTickJson(
                deltaSecs = 60uL,
                screenActive = true,
                foregroundPackage = "com.mattermost.rn",
                foregroundLabel = "Mattermost",
                foregroundCategory = "chat",
                installedApps = sampleInstalledApps,
            )
            val ticked = VesperJson.decodeFromString(SpokeEnforcementStateDto.serializer(), tickedJson)
            assertTrue(ticked.access.activeSecsToday >= 660L)

            // Submit a request and ensure it succeeds and returns an ID.
            val reqId = core.submitRequest(
                kind = "more_time",
                target = null,
                requestedMins = 15u,
                note = "Finishing homework",
            )
            assertTrue(reqId.isNotBlank())
        } finally {
            core.close()
        }
    }

    @Test
    fun parsePairingQrExtractsHubTokenAndChild() {
        val core = VesperSpokeCore.openInMemory(
            deviceId = "android-test-02",
            deviceName = "Tablet Two",
            platform = "android",
            appVersion = "0.15.2",
        )
        try {
            val raw = """{"hub_url":"https://vesper.example.ts.net:8480","sync_token":"tok_abc1234567890abcdef","device_name":"Kids Tablet","child":"maya"}"""
            val parsed = core.parsePairingQrJson(raw)
            assertEquals("https://vesper.example.ts.net:8480", parsed.hubUrl)
            assertEquals("tok_abc1234567890abcdef", parsed.syncToken)
            assertEquals("Kids Tablet", parsed.deviceName)
            assertEquals("maya", parsed.childUsername)
        } finally {
            core.close()
        }
    }
}
