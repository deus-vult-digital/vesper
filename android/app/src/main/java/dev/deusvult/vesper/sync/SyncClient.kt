package dev.deusvult.vesper.sync

import okhttp3.ConnectionSpec
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.net.Inet4Address
import java.net.InetAddress
import java.net.URI
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.Base64
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager

/**
 * HTTP/JSON client talking to Vesper Hub endpoints (`/api/sync/heartbeat` and `/api/pair/...`).
 *
 * Security rule: cleartext `http://` is permitted ONLY for private RFC1918 LAN IPs or `.local`
 * addresses (Home Wi-Fi Hub access on port 8480), until the tablet knows the Hub's key. Tailscale `.ts.net` and public hosts MUST use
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

    /** With [hubPin], the server must hold exactly that key. */
    fun postJson(url: String, bodyJson: String, bearerToken: String? = null, hubPin: String? = null): String =
        send(url, Request.Builder().post(bodyJson.toRequestBody(JSON_MEDIA)), bearerToken, hubPin)

    fun getJson(url: String, hubPin: String? = null): String = send(url, Request.Builder(), null, hubPin)

    @Volatile
    private var pinned: Pair<String, OkHttpClient>? = null

    /** A Hub at a home address has no public certificate, so its key is compared instead of its name and issuer. */
    private fun clientFor(pin: String): OkHttpClient {
        pinned?.let { (known, client) -> if (known == pin) return client }
        val trust = object : X509TrustManager {
            override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
                val hash = MessageDigest.getInstance("SHA-256").digest(chain[0].publicKey.encoded)
                if ("sha256//" + Base64.getEncoder().encodeToString(hash) != pin) {
                    throw CertificateException("This is not the Hub this tablet was paired with")
                }
            }
            override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) = throw CertificateException()
            override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
        }
        val tls = SSLContext.getInstance("TLS").apply { init(null, arrayOf(trust), null) }
        return http.newBuilder()
            .sslSocketFactory(tls.socketFactory, trust)
            .hostnameVerifier { _, _ -> true }
            .connectionSpecs(listOf(ConnectionSpec.MODERN_TLS))
            .followRedirects(false)
            .build()
            .also { pinned = pin to it }
    }

    private fun send(url: String, builder: Request.Builder, bearerToken: String?, hubPin: String?): String {
        validateTransportSecurity(url)
        require(hubPin == null || url.startsWith("https://")) { "A Hub key needs an https:// address" }
        builder.url(url).header("Accept", "application/json")
        if (!bearerToken.isNullOrBlank()) {
            builder.header("Authorization", "Bearer ${bearerToken.trim()}")
        }
        (hubPin?.let(::clientFor) ?: http).newCall(builder.build()).execute().use { resp ->
            val body = resp.body?.string().orEmpty()
            if (!resp.isSuccessful) {
                throw IllegalStateException("HTTP ${resp.code}: ${body.take(200)}")
            }
            return body
        }
    }
}
