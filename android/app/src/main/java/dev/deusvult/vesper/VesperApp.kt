package dev.deusvult.vesper

import android.app.Application
import android.content.Context
import android.os.Build
import android.provider.Settings
import dev.deusvult.vesper.apps.AndroidAppCatalog
import dev.deusvult.vesper.dpc.DeviceOwnerController
import dev.deusvult.vesper.model.LiveAppStatus
import dev.deusvult.vesper.model.SpokeEnforcementStateDto
import dev.deusvult.vesper.model.VesperJson
import dev.deusvult.vesper.sync.SyncClient
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import uniffi.vesper_core.VesperSpokeCore
import java.io.File

class VesperApp : Application() {

    lateinit var core: VesperSpokeCore
        private set
    lateinit var catalog: AndroidAppCatalog
        private set
    lateinit var deviceOwner: DeviceOwnerController
        private set
    lateinit var syncClient: SyncClient
        private set

    private val _status = MutableStateFlow(LiveAppStatus())
    val status: StateFlow<LiveAppStatus> = _status.asStateFlow()

    private val prefs by lazy {
        getSharedPreferences("vesper_android_prefs", Context.MODE_PRIVATE)
    }

    var prefsPinTailscale: Boolean
        get() = prefs.getBoolean("pin_tailscale_vpn", false)
        set(value) {
            prefs.edit().putBoolean("pin_tailscale_vpn", value).apply()
            _status.update { it.copy(tailscalePinned = deviceOwner.isTailscaleAlwaysOnPinned()) }
        }

    override fun onCreate() {
        super.onCreate()
        catalog = AndroidAppCatalog(this)
        deviceOwner = DeviceOwnerController(this, catalog)
        syncClient = SyncClient()

        val dbFile = File(filesDir, "vesper-spoke.db")
        val androidId = Settings.Secure.getString(contentResolver, Settings.Secure.ANDROID_ID)
            ?.take(12)
            ?.ifBlank { "tablet" }
            ?: "tablet"
        val deviceId = "android-$androidId"
        val deviceName = "${Build.MANUFACTURER.replaceFirstChar { it.uppercase() }} ${Build.MODEL}".trim()

        core = VesperSpokeCore.open(
            dbPath = dbFile.absolutePath,
            deviceId = deviceId,
            deviceName = deviceName,
            platform = "android",
            appVersion = BuildConfig.VERSION_NAME,
        )

        core.setSeesApps(catalog.hasUsageStatsPermission())
        refreshStatusSnapshot()
    }

    fun refreshStatusSnapshot(): SpokeEnforcementStateDto {
        val apps = catalog.discoverInstalledApps()
        val json = core.evaluateStateJson(apps)
        return VesperJson.decodeFromString(SpokeEnforcementStateDto.serializer(), json).also(::showState)
    }

    fun showState(state: SpokeEnforcementStateDto) {
        val seesApps = catalog.hasUsageStatsPermission()
        core.setSeesApps(seesApps)
        if (state.paired && !seesApps && _status.value.hasUsageStatsAccess) {
            core.recordAuditEvent("warn", "usage_access_off", "Usage access was turned off on the tablet, so apps with a time limit stay closed")
        }
        _status.update {
            it.copy(
                isDeviceOwner = deviceOwner.isDeviceOwner(),
                hasUsageStatsAccess = seesApps,
                tailscaleInstalled = catalog.isTailscaleInstalled(),
                tailscalePinned = deviceOwner.isTailscaleAlwaysOnPinned(),
                state = state,
            )
        }
    }

    /** False while Android's first-time setup screens are still open. */
    fun isSetupFinished(): Boolean =
        Settings.Global.getInt(contentResolver, Settings.Global.DEVICE_PROVISIONED, 1) != 0

    fun updateStatus(transform: (LiveAppStatus) -> LiveAppStatus) {
        _status.update(transform)
    }
}
