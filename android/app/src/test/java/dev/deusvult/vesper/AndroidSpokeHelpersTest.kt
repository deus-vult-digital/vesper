package dev.deusvult.vesper

import android.content.pm.ApplicationInfo
import dev.deusvult.vesper.apps.AndroidAppCatalog
import dev.deusvult.vesper.sync.SelfUpdater
import dev.deusvult.vesper.sync.SyncClient
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class AndroidSpokeHelpersTest {

    @Test
    fun transportSecurityAllowsHttpsAndRfc1918LanHttpOnly() {
        // HTTPS is always allowed.
        SyncClient.validateTransportSecurity("https://hub.example.ts.net:8480")
        SyncClient.validateTransportSecurity("https://vesper.example.org")

        // Plain HTTP is allowed only for private LAN / loopback hosts.
        SyncClient.validateTransportSecurity("http://192.168.1.25:8480")
        SyncClient.validateTransportSecurity("http://10.0.0.4:8480")
        SyncClient.validateTransportSecurity("http://172.16.5.2:8480")
        SyncClient.validateTransportSecurity("http://127.0.0.1:8480")
        SyncClient.validateTransportSecurity("http://vesper-hub.local:8480")

        // Plain HTTP over public Internet or Tailscale CGNAT (100.64.0.0/10) must be rejected.
        assertThrows(IllegalArgumentException::class.java) {
            SyncClient.validateTransportSecurity("http://100.64.0.12:8480")
        }
        assertThrows(IllegalArgumentException::class.java) {
            SyncClient.validateTransportSecurity("http://hub.example.com:8480")
        }
        assertThrows(IllegalArgumentException::class.java) {
            SyncClient.validateTransportSecurity("ftp://192.168.1.25:8480")
        }
    }

    @Test
    fun semverComparisonAndSha256WorkCorrectly() {
        assertTrue(SelfUpdater.isNewerSemver("0.16.0", "0.15.2"))
        assertTrue(SelfUpdater.isNewerSemver("v0.15.3", "0.15.2"))
        assertTrue(SelfUpdater.isNewerSemver("1.0.0", "0.99.9"))
        assertFalse(SelfUpdater.isNewerSemver("0.15.2", "0.15.2"))
        assertFalse(SelfUpdater.isNewerSemver("0.15.1", "0.15.2"))

        val tmp = File.createTempFile("vesper-sha-test", ".bin")
        try {
            tmp.writeText("vesper-android-spoke")
            assertEquals(
                "3f0e06a2978d7a8f6a0b6c613f6c61a7d7924f84cb97c69e7db289f53d28070f".length,
                SelfUpdater.sha256Hex(tmp).length,
            )
            val empty = File.createTempFile("vesper-empty", ".bin")
            try {
                // Standard SHA-256 of empty byte stream
                assertEquals(
                    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                    SelfUpdater.sha256Hex(empty),
                )
            } finally {
                empty.delete()
            }
        } finally {
            tmp.delete()
        }
    }

    @Test
    fun inferCategoryClassifiesBrowsersGamesAndChat() {
        assertEquals(
            "browsers",
            AndroidAppCatalog.inferCategory("com.android.chrome", ApplicationInfo.CATEGORY_UNDEFINED, false),
        )
        assertEquals(
            "browsers",
            AndroidAppCatalog.inferCategory("com.unknown.webviewbrowser", ApplicationInfo.CATEGORY_UNDEFINED, true),
        )
        assertEquals(
            "games",
            AndroidAppCatalog.inferCategory("com.mojang.minecraftpe", ApplicationInfo.CATEGORY_GAME, false),
        )
        assertEquals(
            "chat",
            AndroidAppCatalog.inferCategory("com.mattermost.rn", ApplicationInfo.CATEGORY_UNDEFINED, false),
        )
        assertNull(
            AndroidAppCatalog.inferCategory("com.duolingo", ApplicationInfo.CATEGORY_UNDEFINED, false),
        )
    }
}
