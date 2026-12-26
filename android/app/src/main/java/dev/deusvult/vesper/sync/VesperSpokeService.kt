package dev.deusvult.vesper.sync

import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import androidx.core.app.NotificationCompat
import dev.deusvult.vesper.VesperApp
import dev.deusvult.vesper.model.HeartbeatApplyResultDto
import dev.deusvult.vesper.model.SpokeEnforcementStateDto
import dev.deusvult.vesper.model.VesperJson
import dev.deusvult.vesper.ui.LockScreenActivity
import dev.deusvult.vesper.ui.MainActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** Whole seconds since the previous call. The leftover part of a second counts towards the next call. */
class TickClock(private var lastMs: Long) {
    fun elapsedSecs(nowMs: Long): Long {
        val secs = (nowMs - lastMs).coerceAtLeast(0L) / 1000L
        lastMs += secs * 1000L
        return secs
    }
}

/** Notification title and text for a request the Hub has settled. */
fun requestResolutionNotice(status: String): Pair<String, String> = when (status) {
    "approved" -> "Parent approved your request" to "Extra time or app access is now active."
    "denied" -> "Parent denied your request" to "Your request was not approved."
    // The Hub turned it away itself, so no parent has seen it.
    else -> "Your request was not sent" to "It came too soon after another request. You can ask again later."
}

/**
 * Persistent foreground service owning:
 * 1. 5-second monotonic screen-time & per-app accounting ticks (`SystemClock.elapsedRealtime()`).
 * 2. Immediate OS enforcement via `DeviceOwnerController` (package suspension, browser stub,
 *    managed browser policies, Private DNS, Lock Task bedtime/limit lock screen).
 * 3. 30-second Hub `/api/sync/heartbeat` loop + immediate wakeup on PIN unlocks, requests,
 *    or Time Bank redemptions.
 * 4. 15m / 5m / 1m screen-time warning notifications and Hub-resolved request alerts.
 */
class VesperSpokeService : Service() {

    companion object {
        private const val TAG = "VesperSpokeService"
        private const val CHANNEL_SERVICE = "vesper_service"
        private const val CHANNEL_ALERTS = "vesper_alerts"
        private const val NOTIF_SERVICE_ID = 1001
        private const val NOTIF_WARNING_ID = 1002
        private const val NOTIF_REQUEST_ID = 1003

        const val ACTION_SYNC_NOW = "dev.deusvult.vesper.ACTION_SYNC_NOW"

        private val syncWakeup = Channel<Unit>(Channel.CONFLATED)

        fun start(context: Context) {
            val intent = Intent(context.applicationContext, VesperSpokeService::class.java)
            context.applicationContext.startForegroundService(intent)
        }

        fun requestImmediateSync(context: Context) {
            syncWakeup.trySend(Unit)
            val intent = Intent(context.applicationContext, VesperSpokeService::class.java).apply {
                action = ACTION_SYNC_NOW
            }
            runCatching { context.applicationContext.startForegroundService(intent) }
        }
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var tickJob: Job? = null
    private var syncJob: Job? = null
    private var updateJob: Job? = null
    private val tickClock = TickClock(SystemClock.elapsedRealtime())
    private var lastWarningLevel: String = "none"
    private var lastUpdateCheckElapsedMs: Long = 0L

    private val vesperApp: VesperApp get() = application as VesperApp

    /** Registered here because Android does not deliver this broadcast to receivers in the manifest. */
    private val packageAddedReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val pkg = intent.data?.schemeSpecificPart ?: return
            if (pkg == packageName) return
            val isNew = !intent.getBooleanExtra(Intent.EXTRA_REPLACING, false)
            scope.launch {
                runCatching { handlePackageAdded(pkg, isNew) }
                    .onFailure { Log.w(TAG, "Checking $pkg failed: ${it.message}") }
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        createNotificationChannels()
        startAsForeground("Vesper active")
        vesperApp.deviceOwner.applyAntiTamperBaseline(pinTailscaleVpn = vesperApp.prefsPinTailscale)
        registerReceiver(
            packageAddedReceiver,
            IntentFilter(Intent.ACTION_PACKAGE_ADDED).apply { addDataScheme("package") },
        )
        startLoops()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_SYNC_NOW) syncWakeup.trySend(Unit)
        return START_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        unregisterReceiver(packageAddedReceiver)
        scope.cancel()
        super.onDestroy()
    }

    private fun startLoops() {
        if (tickJob?.isActive != true) {
            tickJob = scope.launch {
                while (isActive) {
                    runCatching { runEnforcementTick() }
                        .onFailure { Log.w(TAG, "Tick error: ${it.message}") }
                    delay(5_000L)
                }
            }
        }
        if (syncJob?.isActive != true) {
            syncJob = scope.launch {
                while (isActive) {
                    runCatching { runHeartbeatOnce() }
                        .onFailure { Log.w(TAG, "Sync error: ${it.message}") }
                    withTimeoutOrNull(30_000L) {
                        syncWakeup.receive()
                    }
                }
            }
        }
    }

    private fun isScreenActivelyUnlocked(): Boolean {
        val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
        val km = getSystemService(Context.KEYGUARD_SERVICE) as KeyguardManager
        return pm.isInteractive && !km.isKeyguardLocked
    }

    private fun runEnforcementTick() {
        val deltaSecs = tickClock.elapsedSecs(SystemClock.elapsedRealtime())
        val active = isScreenActivelyUnlocked()
        val apps = vesperApp.catalog.discoverInstalledApps()
        val fg = if (active) vesperApp.catalog.detectForegroundApp() else null

        val stateJson = vesperApp.core.recordTickJson(
            deltaSecs = deltaSecs.toULong(),
            screenActive = active,
            foregroundPackage = fg?.packageId,
            foregroundLabel = fg?.label,
            foregroundCategory = fg?.category,
            installedApps = apps,
        )
        val state = VesperJson.decodeFromString(SpokeEnforcementStateDto.serializer(), stateJson)
        applyEnforcement(state)
    }

    private fun runHeartbeatOnce() {
        val apps = vesperApp.catalog.discoverInstalledApps()
        val currentState = vesperApp.refreshStatusSnapshot()
        if (!currentState.paired) return

        val hb = try {
            vesperApp.core.buildHeartbeatRequest(
                installedApps = apps,
                screenActive = isScreenActivelyUnlocked(),
                lanIp = LanDiscovery.localLanIpv4(),
            )
        } catch (e: Exception) {
            vesperApp.updateStatus { it.copy(lastSyncError = e.message) }
            return
        }

        try {
            val respJson = vesperApp.syncClient.postJson(
                url = hb.endpointUrl,
                bodyJson = hb.bodyJson,
                bearerToken = hb.bearerToken,
                hubPin = hb.hubPin,
            )
            val applyJson = vesperApp.core.applyHeartbeatResponseJson(respJson, apps)
            val result = VesperJson.decodeFromString(HeartbeatApplyResultDto.serializer(), applyJson)
            vesperApp.updateStatus { it.copy(lastSyncError = null) }
            applyEnforcement(result.state)

            for (res in result.resolvedRequests) {
                val (title, text) = requestResolutionNotice(res.status)
                postAlertNotification(NOTIF_REQUEST_ID, title, text)
            }

            // Encrypt the connection from now on, once that works with the key the Hub offered.
            result.offeredHub?.let { hub ->
                runCatching {
                    vesperApp.syncClient.getJson(hub.hubUrl.replaceFirst("http://", "https://") + "/api/pair/hub", hub.pin)
                    vesperApp.core.trustHubPin(hub.hubUrl, hub.pin)
                }.onFailure { Log.i(TAG, "Hub encryption is not available yet: ${it.message}") }
            }

            // Follow Hub migration redirect safely if advertised.
            val redirect = result.redirectHubUrl?.trim()?.trimEnd('/')
            val currentHub = result.state.hubUrl?.trim()?.trimEnd('/')
            if (!redirect.isNullOrBlank() && redirect != currentHub) {
                runCatching {
                    val probeUrl = "$redirect/api/sync/heartbeat"
                    vesperApp.syncClient.postJson(probeUrl, hb.bodyJson, hb.bearerToken)
                    vesperApp.core.updateHubUrl(redirect)
                    Log.i(TAG, "Migrated tablet Spoke to new Hub $redirect")
                }
            }

            // Check GitHub Releases for silent Device Owner APK updates every 6 hours. The download has its own
            // job so that syncing continues meanwhile.
            val nowMs = SystemClock.elapsedRealtime()
            if (updateJob?.isActive != true && vesperApp.deviceOwner.isDeviceOwner() &&
                (lastUpdateCheckElapsedMs == 0L || nowMs - lastUpdateCheckElapsedMs > 6 * 3600_000L)
            ) {
                lastUpdateCheckElapsedMs = nowMs
                updateJob = scope.launch {
                    runCatching { SelfUpdater.checkAndInstallIfNewer(this@VesperSpokeService, isDeviceOwner = true) }
                        .onFailure { Log.w(TAG, "Update check failed: ${it.message}") }
                }
            }
        } catch (e: Exception) {
            Log.w(TAG, "Heartbeat failed (offline enforcement continues): ${e.message}")
            vesperApp.updateStatus { it.copy(lastSyncError = e.message) }
        }
    }

    private fun handlePackageAdded(packageName: String, isNew: Boolean) {
        val state = vesperApp.refreshStatusSnapshot()
        if (!state.paired) return
        vesperApp.deviceOwner.enforceState(state)
        if (isNew && packageName in state.blockedPackages && packageName in vesperApp.catalog.suspendedPackages()) {
            vesperApp.core.recordAuditEvent(
                severity = "warn",
                action = "app_blocked",
                details = "auto-suspended newly installed package $packageName on tablet",
            )
            syncWakeup.trySend(Unit)
        }
    }

    private fun applyEnforcement(state: SpokeEnforcementStateDto) {
        vesperApp.updateStatus {
            it.copy(
                isDeviceOwner = vesperApp.deviceOwner.isDeviceOwner(),
                hasUsageStatsAccess = vesperApp.catalog.hasUsageStatsPermission(),
                tailscaleInstalled = vesperApp.catalog.isTailscaleInstalled(),
                tailscalePinned = vesperApp.deviceOwner.isTailscaleAlwaysOnPinned(),
                state = state,
            )
        }
        vesperApp.deviceOwner.enforceState(state)

        val summary = buildNotificationSummary(state)
        updateForegroundNotification(summary)

        if (state.paired && state.boundUsername != null) {
            val warn = state.access.warningLevel
            // One warning, as on laptops. The Vesper notification always shows the time left.
            if (state.access.allowed && warn == "five_min" && warn != lastWarningLevel) {
                val mins = ((state.access.remainingSecs ?: 0L) + 59L) / 60L
                val title = if (state.access.limitedByWindow) "Bedtime approaching" else "Screen time warning"
                val text = if (state.access.limitedByWindow) {
                    "$mins minute(s) until bedtime (${state.access.windowEndsAt ?: "soon"})."
                } else {
                    "$mins minute(s) of screen time remaining today."
                }
                postAlertNotification(NOTIF_WARNING_ID, title, text)
            }
            lastWarningLevel = warn

            // Locking the screen during Android's first-time setup would leave the tablet half set up.
            if (!state.access.allowed && isScreenActivelyUnlocked() && vesperApp.isSetupFinished()) {
                val lockIntent = Intent(this, LockScreenActivity::class.java).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                }
                startActivity(lockIntent)
            }
        }
    }

    private fun buildNotificationSummary(state: SpokeEnforcementStateDto): String {
        if (!state.paired) return "Not paired — open Vesper to link with Hub"
        val child = state.displayName ?: state.boundUsername ?: "Unbound"
        if (!state.access.allowed) return "$child · Locked (${state.access.lockReason ?: "limit reached"})"
        val rem = state.access.remainingSecs
        val timePart = if (rem != null) {
            val mins = (rem + 59L) / 60L
            "${mins}m left"
        } else {
            "Active"
        }
        val browserPart = if (state.blockAllBrowsers) " · Browsers blocked" else ""
        return "$child · $timePart$browserPart"
    }

    private fun createNotificationChannels() {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_SERVICE, "Vesper Protection", NotificationManager.IMPORTANCE_LOW)
        )
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_ALERTS, "Screen Time Alerts", NotificationManager.IMPORTANCE_HIGH)
        )
    }

    private fun buildServiceNotification(text: String): Notification {
        val openIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Builder(this, CHANNEL_SERVICE)
            .setSmallIcon(android.R.drawable.ic_lock_lock)
            .setContentTitle("Vesper Family Guard")
            .setContentText(text)
            .setOngoing(true)
            .setContentIntent(openIntent)
            .build()
    }

    private fun startAsForeground(text: String) {
        val notif = buildServiceNotification(text)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(NOTIF_SERVICE_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(NOTIF_SERVICE_ID, notif)
        }
    }

    private fun updateForegroundNotification(text: String) {
        val nm = getSystemService(NotificationManager::class.java)
        nm.notify(NOTIF_SERVICE_ID, buildServiceNotification(text))
    }

    private fun postAlertNotification(id: Int, title: String, body: String) {
        val nm = getSystemService(NotificationManager::class.java)
        val openIntent = PendingIntent.getActivity(
            this,
            id,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val notif = NotificationCompat.Builder(this, CHANNEL_ALERTS)
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle(title)
            .setContentText(body)
            .setAutoCancel(true)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setContentIntent(openIntent)
            .build()
        nm.notify(id, notif)
    }
}
