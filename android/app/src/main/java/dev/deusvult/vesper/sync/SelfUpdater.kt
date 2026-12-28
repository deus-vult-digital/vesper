package dev.deusvult.vesper.sync

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
import android.util.Log
import dev.deusvult.vesper.BuildConfig
import dev.deusvult.vesper.model.VesperJson
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.ResponseBody
import java.io.File
import java.security.MessageDigest
import java.util.concurrent.TimeUnit

/**
 * Direct GitHub Releases APK self-updater outside Google Play.
 *
 * In Device Owner mode, `PackageInstaller.Session.commit()` updates Vesper silently
 * with zero user prompt when the signing certificate matches and `versionCode` increases.
 */
object SelfUpdater {
    private const val TAG = "VesperSelfUpdater"
    private const val RELEASES_API = "https://api.github.com/repos/deus-vult-digital/vesper/releases/latest"

    private val client = OkHttpClient.Builder()
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(30, TimeUnit.SECONDS)
        .build()

    fun isNewerSemver(candidate: String, current: String): Boolean {
        fun parse(v: String): Triple<Int, Int, Int> {
            val base = v.trim().removePrefix("v").substringBefore("-")
            val p = base.split(".").mapNotNull { it.toIntOrNull() }
            return Triple(p.getOrElse(0) { 0 }, p.getOrElse(1) { 0 }, p.getOrElse(2) { 0 })
        }
        val (a1, a2, a3) = parse(candidate)
        val (b1, b2, b3) = parse(current)
        if (a1 != b1) return a1 > b1
        if (a2 != b2) return a2 > b2
        return a3 > b3
    }

    /**
     * Returns what happened, for the parent to read. One at a time, because the service and the
     * "Check APK Update" button download to the same file.
     */
    @Synchronized
    fun checkAndInstallIfNewer(context: Context, isDeviceOwner: Boolean): String {
        val current = BuildConfig.VERSION_NAME
        // An update restarts Vesper, which can leave the previous download behind.
        context.cacheDir.listFiles { f -> f.name.startsWith("vesper-android-") }?.forEach { it.delete() }
        val req = Request.Builder()
            .url(RELEASES_API)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "vesper-android/$current")
            .build()
        val body = client.newCall(req).execute().use { resp ->
            if (!resp.isSuccessful) {
                return "Release check HTTP ${resp.code}"
            }
            resp.body?.string().orEmpty()
        }
        val root = VesperJson.parseToJsonElement(body).jsonObject
        val tag = root["tag_name"]?.jsonPrimitive?.content?.trim().orEmpty()
        val latest = tag.removePrefix("v")
        if (latest.isBlank() || !isNewerSemver(latest, current)) {
            return "Up to date (v$current)"
        }

        val assets = root["assets"]?.jsonArray ?: return "v$latest published (no Android APK asset attached)"
        var apkUrl: String? = null
        var shaUrl: String? = null
        for (item in assets) {
            val obj = item.jsonObject
            val name = obj["name"]?.jsonPrimitive?.content.orEmpty()
            val url = obj["browser_download_url"]?.jsonPrimitive?.content.orEmpty()
            if (name.endsWith(".apk") && name.contains("vesper-android")) {
                apkUrl = url
            } else if (name.endsWith(".apk.sha256") && name.contains("vesper-android")) {
                shaUrl = url
            }
        }
        if (apkUrl.isNullOrBlank() || shaUrl.isNullOrBlank() ||
            !apkUrl.startsWith("https://") || !shaUrl.startsWith("https://")
        ) {
            return "v$latest found, waiting for signed APK + SHA256"
        }

        val expectedSha = download(shaUrl) { it.string() }.trim().split(Regex("\\s+")).first()

        val apkFile = File(context.cacheDir, "vesper-android-$latest.apk")
        try {
            download(apkUrl) { body -> apkFile.outputStream().use { body.byteStream().copyTo(it) } }
            if (!sha256Hex(apkFile).equals(expectedSha, ignoreCase = true)) {
                return "SHA-256 mismatch; aborted update"
            }
            installApkViaSession(context, apkFile)
        } finally {
            // Android's install session has its own copy by now.
            apkFile.delete()
        }
        return if (isDeviceOwner) "Installing v$latest silently (Device Owner)" else "Downloaded v$latest (tap to confirm)"
    }

    private fun <T> download(url: String, read: (ResponseBody) -> T): T =
        client.newCall(Request.Builder().url(url).build()).execute().use { resp ->
            if (!resp.isSuccessful) error("Download failed HTTP ${resp.code}")
            read(resp.body ?: error("Empty download"))
        }

    fun sha256Hex(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buf = ByteArray(16 * 1024)
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                digest.update(buf, 0, n)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    private fun installApkViaSession(context: Context, apkFile: File) {
        val installer = context.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(context.packageName)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
            }
        }
        val sessionId = installer.createSession(params)
        installer.openSession(sessionId).use { session ->
            apkFile.inputStream().use { input ->
                session.openWrite("vesper_update", 0, apkFile.length()).use { out ->
                    input.copyTo(out)
                    session.fsync(out)
                }
            }
            val callbackIntent = Intent(context, SelfUpdateResultReceiver::class.java)
            val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE
            } else {
                PendingIntent.FLAG_UPDATE_CURRENT
            }
            val pending = PendingIntent.getBroadcast(context, sessionId, callbackIntent, flags)
            session.commit(pending.intentSender)
        }
    }
}

class SelfUpdateResultReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        val msg = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE).orEmpty()
        Log.i("VesperSelfUpdater", "APK install status=$status msg=$msg")
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            val confirm = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)
            confirm?.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            if (confirm != null) {
                runCatching { context.startActivity(confirm) }
            }
        }
    }
}
