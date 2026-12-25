package dev.deusvult.vesper.dpc

import android.app.Activity
import android.app.admin.DevicePolicyManager
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.PersistableBundle
import dev.deusvult.vesper.VesperApp
import dev.deusvult.vesper.sync.VesperSpokeService

/**
 * Factory-reset QR setup, step 1 (required since Android 12): tells Android that Vesper manages the whole
 * tablet, and passes the pairing details from the QR code on to [PolicyComplianceActivity].
 */
class GetProvisioningModeActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val mode = DevicePolicyManager.PROVISIONING_MODE_FULLY_MANAGED_DEVICE
        val allowedModes = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            intent.getIntegerArrayListExtra(DevicePolicyManager.EXTRA_PROVISIONING_ALLOWED_PROVISIONING_MODES)
        } else {
            null
        }
        if (allowedModes == null || mode in allowedModes) {
            val extras = intent.getParcelableExtra<PersistableBundle>(
                DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE
            )
            setResult(
                RESULT_OK,
                Intent()
                    .putExtra(DevicePolicyManager.EXTRA_PROVISIONING_MODE, mode)
                    .putExtra(DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE, extras),
            )
        }
        finish()
    }
}

/** Factory-reset QR setup, step 2: Vesper is now Device Owner, so pair, lock the tablet down and start. */
class PolicyComplianceActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val app = application as VesperApp
        VesperAdminReceiver.applyProvisioningExtras(app, intent)
        app.deviceOwner.applyAntiTamperBaseline(pinTailscaleVpn = app.prefsPinTailscale)
        runCatching { VesperSpokeService.start(this) }
        setResult(RESULT_OK)
        finish()
    }
}
