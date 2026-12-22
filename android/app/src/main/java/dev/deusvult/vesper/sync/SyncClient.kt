package dev.deusvult.vesper.sync

import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.net.Inet4Address
import java.net.InetAddress
import java.net.URI
import java.util.concurrent.TimeUnit

/**
 * HTTP/JSON client talking to Vesper Hub endpoints (`/api/sync/heartbeat` and `/api/pair/...`).
 *
 * Security rule: cleartext `http://` is permitted ONLY for private RFC1918 LAN IPs or `.local`
 * addresses (Home Wi-Fi Hub access on port 8480). Tailscale `.ts.net` and public hosts MUST use
 * `https://`.
 */
class SyncClient(
    private val http: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(8, TimeUnit.SECONDS)
        .readTimeout(12, TimeUnit.SECONDS)
        .writeTimeout(12, TimeUnit.SECONDS)
        .build(),
) {
    companion object {
        private val JSON_MEDIA = "application/json; charset=utf-8".toMediaType()

        fun validateTransportSecurity(url: String) {
            val uri = URI(url)
            val scheme = uri.scheme?.lowercase() ?: throw IllegalArgumentException("Missing URL scheme")
            if (scheme == "https") return
            if (scheme != "http") {
                throw IllegalArgumentException("Unsupported URL scheme: $scheme")
            }
            val host = uri.host?.lowercase() ?: throw IllegalArgumentException("Missing host")
            if (host == "localhost" || host == "127.0.0.1" || host.endsWith(".local")) return
            val isPrivateIp = runCatching {
                val addr = InetAddress.getByName(host)
                addr is Inet4Address && (addr.isSiteLocalAddress || addr.isLoopbackAddress || addr.isLinkLocalAddress)
            }.getOrDefault(false)
            if (!isPrivateIp) {
                throw IllegalArgumentException(
                    "Cleartext HTTP is only allowed on Home Wi-Fi LAN IPs; use https:// for $host"
                )
            }
        }
    }

    fun postJson(url: String, bodyJson: String, bearerToken: String? = null): String {
        validateTransportSecurity(url)
        val reqBuilder = Request.Builder()
            .url(url)
            .post(bodyJson.toRequestBody(JSON_MEDIA))
            .header("Accept", "application/json")
        if (!bearerToken.isNullOrBlank()) {
            reqBuilder.header("Authorization", "Bearer ${bearerToken.trim()}")
        }
        http.newCall(reqBuilder.build()).execute().use { resp ->
            val body = resp.body?.string().orEmpty()
            if (!resp.isSuccessful) {
                throw IllegalStateException("HTTP ${resp.code}: ${body.take(200)}")
            }
            return body
        }
    }

    fun getJson(url: String, bearerToken: String? = null): String {
        validateTransportSecurity(url)
        val reqBuilder = Request.Builder()
            .url(url)
            .get()
            .header("Accept", "application/json")
        if (!bearerToken.isNullOrBlank()) {
            reqBuilder.header("Authorization", "Bearer ${bearerToken.trim()}")
        }
        http.newCall(reqBuilder.build()).execute().use { resp ->
            val body = resp.body?.string().orEmpty()
            if (!resp.isSuccessful) {
                throw IllegalStateException("HTTP ${resp.code}: ${body.take(200)}")
            }
            return body
        }
    }
}
