package dev.deusvult.vesper.dpc

import android.app.admin.DeviceAdminReceiver
import android.app.admin.DevicePolicyManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.PersistableBundle
import android.util.Log
import dev.deusvult.vesper.VesperApp
import dev.deusvult.vesper.sync.VesperSpokeService
import dev.deusvult.vesper.ui.MainActivity

/**
 * Device Owner (DPC) receiver for Vesper Android tablets.
 *
 * Provisioning options (no Google Play or EMM required):
 * 1. ADB one-liner on a tablet with accounts temporarily removed:
 *      adb shell dpm set-device-owner dev.deusvult.vesper/.dpc.VesperAdminReceiver
 * 2. Factory-reset QR code (tap Android Setup Wizard welcome screen 6 times)
 *    with optional EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE containing hub_url,
 *    sync_token, device_name, child_username, and tailscale_always_on.
 */
class VesperAdminReceiver : DeviceAdminReceiver() {

    companion object {
        private const val TAG = "VesperAdminReceiver"
        const val EXTRA_HUB_URL = "hub_url"
        const val EXTRA_SYNC_TOKEN = "sync_token"
        const val EXTRA_DEVICE_NAME = "device_name"
        const val EXTRA_CHILD_USERNAME = "child_username"
        const val EXTRA_TAILSCALE_ALWAYS_ON = "tailscale_always_on"

        fun componentName(context: Context): ComponentName =
            ComponentName(context.applicationContext, VesperAdminReceiver::class.java)

        /** Pairs from the QR code's extras. Does nothing once paired, because Android may deliver them twice. */
        fun applyProvisioningExtras(app: VesperApp, intent: Intent) {
            val extras = intent.getParcelableExtra<PersistableBundle>(
                DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE
            )
            if (extras == null || app.refreshStatusSnapshot().paired) return
            val hubUrl = extras.getString(EXTRA_HUB_URL)?.trim().orEmpty()
            val syncToken = extras.getString(EXTRA_SYNC_TOKEN)?.trim().orEmpty()
            val devName = extras.getString(EXTRA_DEVICE_NAME)?.trim()?.takeIf { it.isNotEmpty() }
            val childUser = extras.getString(EXTRA_CHILD_USERNAME)?.trim()?.takeIf { it.isNotEmpty() }
            app.prefsPinTailscale = extras.getBoolean(EXTRA_TAILSCALE_ALWAYS_ON, false)
            if (hubUrl.isNotEmpty() && syncToken.isNotEmpty()) {
                runCatching {
                    app.core.configureManualPairing(hubUrl, syncToken, devName, childUser)
                }.onFailure { err ->
                    Log.w(TAG, "Failed to apply provisioning Hub extras: ${err.message}")
                }
            }
        }
    }

    override fun onEnabled(context: Context, intent: Intent) {
        super.onEnabled(context, intent)
        Log.i(TAG, "Vesper Device Admin enabled")
        protectTablet(context)
    }

    override fun onReceive(context: Context, intent: Intent) {
        super.onReceive(context, intent)
        // `dpm set-device-owner` calls onEnabled first, while Vesper is not Device Owner yet.
        if (intent.action == DevicePolicyManager.ACTION_DEVICE_OWNER_CHANGED) protectTablet(context)
    }

    private fun protectTablet(context: Context) {
        val app = context.applicationContext as? VesperApp ?: return
        // During factory-reset setup this waits for PolicyComplianceActivity: starting services earlier can break setup.
        if (!app.deviceOwner.isDeviceOwner() || !app.isSetupFinished()) return
        app.deviceOwner.applyAntiTamperBaseline(pinTailscaleVpn = app.prefsPinTailscale)
        runCatching { VesperSpokeService.start(context) }
    }

    override fun onProfileProvisioningComplete(context: Context, intent: Intent) {
        super.onProfileProvisioningComplete(context, intent)
        Log.i(TAG, "Device Owner QR provisioning complete")
        val app = context.applicationContext as? VesperApp ?: return
        applyProvisioningExtras(app, intent)
        app.deviceOwner.applyAntiTamperBaseline(pinTailscaleVpn = app.prefsPinTailscale)
        VesperSpokeService.start(context)

        val launch = Intent(context, MainActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        }
        context.startActivity(launch)
    }
}
