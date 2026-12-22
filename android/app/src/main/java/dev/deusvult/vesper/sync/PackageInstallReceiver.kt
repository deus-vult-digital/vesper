package dev.deusvult.vesper.sync

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

class PackageInstallReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val action = intent.action ?: return
        if (action == Intent.ACTION_PACKAGE_ADDED || action == Intent.ACTION_PACKAGE_REPLACED) {
            val pkg = intent.data?.schemeSpecificPart ?: return
            if (pkg != context.packageName) {
                VesperSpokeService.notifyPackageAdded(context, pkg)
            }
        }
    }
}
