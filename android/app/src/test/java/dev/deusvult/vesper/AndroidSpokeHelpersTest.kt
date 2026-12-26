package dev.deusvult.vesper

import android.content.pm.ApplicationInfo
import dev.deusvult.vesper.apps.AndroidAppCatalog
import dev.deusvult.vesper.apps.ForegroundTracker
import dev.deusvult.vesper.dpc.PrivateDnsUpdater
import dev.deusvult.vesper.dpc.SuspensionChanges
import dev.deusvult.vesper.dpc.suspensionChanges
import dev.deusvult.vesper.sync.SelfUpdater
import dev.deusvult.vesper.sync.SyncClient
import dev.deusvult.vesper.sync.TickClock
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.security.KeyStore
import java.security.MessageDigest
import java.util.Base64
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLException
import kotlin.concurrent.thread
import kotlin.io.path.createTempDirectory

class AndroidSpokeHelpersTest {

    @Test
    fun anAppThatStaysOpenKeepsCounting() {
        val hour = 3_600_000L
        val opened = mutableListOf("game" to 2 * hour)
        val events = { start: Long, end: Long -> opened.filter { it.second in start until end } }
        val tracker = ForegroundTracker(events)
        val counted = (2 * hour + 5_000L..3 * hour step 5_000L).count { tracker.packageAt(it) == "game" }
        assertEquals("one hour in one app is 720 five-second ticks", 720, counted)

        // Restarting Vesper mid-game must not lose the game.
        val restarted = ForegroundTracker(events)
        assertEquals("game", restarted.packageAt(3 * hour))

        // A switch counts from the next tick, even when Android reports it late.
        assertEquals("game", restarted.packageAt(3 * hour + 10_000L))
        opened += "drawing" to 3 * hour + 8_000L
        assertEquals("drawing", restarted.packageAt(3 * hour + 15_000L))

        // The clock is set back an hour, then the child opens another app.
        assertEquals("game", restarted.packageAt(2 * hour + 1_000L))
        opened += "chat" to 2 * hour + 3_000L
        assertEquals("chat", restarted.packageAt(2 * hour + 6_000L))

        // Going to the home screen ends the game.
        opened += "launcher" to 2 * hour + 7_000L
        assertEquals("launcher", restarted.packageAt(2 * hour + 11_000L))
        assertEquals("launcher", restarted.packageAt(2 * hour + 60_000L))
    }

    @Test
    fun anEncryptedHubMustHoldTheRememberedKey() {
        val dir = createTempDirectory("hub-key").toFile()
        val file = File(dir, "hub.p12")
        val made = ProcessBuilder(
            File(System.getProperty("java.home"), "bin/keytool").path, "-genkeypair", "-alias", "hub", "-keyalg", "EC",
            "-dname", "CN=vesper-hub", "-storetype", "PKCS12", "-storepass", "test-only", "-keystore", file.path,
        ).start().waitFor()
        assertEquals(0, made)
        val store = KeyStore.getInstance("PKCS12").apply { file.inputStream().use { load(it, "test-only".toCharArray()) } }
        dir.deleteRecursively()
        val keys = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm()).apply { init(store, "test-only".toCharArray()) }
        val tls = SSLContext.getInstance("TLS").apply { init(keys.keyManagers, null, null) }
        val requests = mutableListOf<String>()
        val server = tls.serverSocketFactory.createServerSocket(0)
        thread(isDaemon = true) {
            while (true) {
                runCatching {
                    server.accept().use { s ->
                        val first = s.getInputStream().bufferedReader().readLine() ?: return@use
                        requests += first
                        s.getOutputStream().write("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".toByteArray())
                    }
                }
            }
        }
        fun pinOf(encoded: ByteArray) = "sha256//" + Base64.getEncoder().encodeToString(MessageDigest.getInstance("SHA-256").digest(encoded))
        val url = "https://127.0.0.1:${server.localPort}/api/pair/hub"
        val client = SyncClient()
        assertEquals("{}", client.getJson(url, pinOf(store.getCertificate("hub").publicKey.encoded)))
        requests.clear()
        assertThrows(SSLException::class.java) { client.getJson(url, pinOf(byteArrayOf(1))) }
        assertThrows("without a key, only public certificates count", SSLException::class.java) { client.getJson(url) }
        assertThrows(IllegalArgumentException::class.java) { client.getJson(url.replace("https", "http"), pinOf(byteArrayOf(1))) }
        assertTrue("nothing may be sent to another machine", requests.isEmpty())
    }

    @Test
    fun slowTicksLoseNoTime() {
        val clock = TickClock(0L)
        // 100 ticks of 5.4 seconds are 540 seconds, not 500.
        assertEquals(540L, (1..100L).sumOf { clock.elapsedSecs(it * 5_400L) })
    }

    @Test
    fun privateDnsIsSetOnlyOnChangeOrAfterAFailure() {
        var now = 0L
        var works = false
        val calls = mutableListOf<String?>()
        val dns = PrivateDnsUpdater(nowMs = { now }, launch = { it() }, set = { calls += it; works })

        dns.want("family.example")
        now = PrivateDnsUpdater.RETRY_MS - 1
        dns.want("family.example")
        assertEquals("a failure is not retried early", listOf<String?>("family.example"), calls)

        works = true
        now = PrivateDnsUpdater.RETRY_MS
        dns.want("family.example")
        now *= 10
        dns.want("family.example")
        assertEquals("one retry, then nothing", listOf<String?>("family.example", "family.example"), calls)

        dns.want(null)
        dns.want(null)
        assertEquals("clearing is one call", listOf("family.example", "family.example", null), calls)
    }

    @Test
    fun aSlowOldPrivateDnsCallDoesNotReplaceANewerSetting() {
        val running = mutableListOf<() -> Unit>()
        var setting: String? = "unset"
        val dns = PrivateDnsUpdater(nowMs = { 0L }, launch = { running += it }, set = { setting = it; true })

        dns.want("old.example")
        dns.want(null)
        assertEquals("want does not wait for Android", "unset", setting)
        running[1]()
        running[0]()
        assertEquals("old.example", setting)
        running[2]()
        assertNull(setting)
        assertEquals(3, running.size)
    }

    @Test
    fun appsLeftSuspendedBeforeARestartAreReleased() {
        assertEquals(
            SuspensionChanges(release = setOf("left.over"), suspend = setOf("new.game")),
            suspensionChanges(
                suspended = setOf("left.over", "chrome", "other.owner"),
                blocked = setOf("chrome", "new.game"),
                released = setOf("other.owner"),
            ),
        )
    }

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
