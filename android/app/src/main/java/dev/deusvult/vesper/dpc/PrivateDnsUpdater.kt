package dev.deusvult.vesper.dpc

/**
 * Decides when to change the Private DNS host. [set] makes the change and says whether it worked. Android
 * connects to the server inside that call, which can take minutes on a bad network, so each call gets its
 * own thread from [launch] and is made only when the host changes or [RETRY_MS] after a failure.
 */
class PrivateDnsUpdater(
    private val nowMs: () -> Long,
    private val launch: (() -> Unit) -> Unit,
    private val set: (host: String?) -> Boolean,
) {
    private var wanted: String? = null
    private var newestCall = 0
    private var retryAtMs: Long? = null

    /** Asks for [host], or for no fixed host when null. Cheap to call on every tick. */
    @Synchronized
    fun want(host: String?) {
        val retryDue = retryAtMs?.let { nowMs() >= it } ?: false
        if (newestCall == 0 || host != wanted || retryDue) start(host)
    }

    private fun start(host: String?) {
        wanted = host
        retryAtMs = null
        val call = ++newestCall
        launch { finished(call, host, set(host)) }
    }

    @Synchronized
    private fun finished(call: Int, host: String?, worked: Boolean) {
        if (call == newestCall) {
            if (!worked) retryAtMs = nowMs() + RETRY_MS
        } else if (worked && host != wanted) {
            // A slow older call has just replaced the newer setting, so make the newer one again.
            start(wanted)
        }
    }

    companion object {
        const val RETRY_MS = 60_000L
    }
}
