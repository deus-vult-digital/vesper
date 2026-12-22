package dev.deusvult.vesper.dpc

import android.app.admin.DevicePolicyManager
import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.UserManager
import android.util.Log
import dev.deusvult.vesper.apps.AndroidAppCatalog
import dev.deusvult.vesper.model.SpokeEnforcementStateDto
import dev.deusvult.vesper.model.WebFilterPolicyDto
import dev.deusvult.vesper.ui.BrowserBlockedActivity

/**
 * Encapsulates every Android DevicePolicyManager (Device Owner / DPC) call:
 * - Anti-tamper baseline (no uninstall, Safe Mode, Force Stop, clock changes, unknown APKs, guest profiles)
 * - OS-native app & browser suspension (`setPackagesSuspended`) with custom Request Access dialog
 * - Enabling/disabling `BrowserBlockedActivity` when `category:browsers` is blocked
 * - Managed Browser Policies (`setApplicationRestrictions`) for Chrome, Brave, Edge, Vivaldi, Firefox
 * - Locked system Private DNS (`setGlobalPrivateDnsModeSpecifiedHost`) without colliding with Tailscale VPN
 * - Lock Task Mode allowlist for bedtime / daily-limit / manual lock screens
 */
class DeviceOwnerController(
    private val context: Context,
    private val catalog: AndroidAppCatalog,
) {
    companion object {
        private const val TAG = "VesperDpc"

        val CHROMIUM_MANAGED_BROWSERS = listOf(
            "com.android.chrome",
            "com.chrome.beta",
            "com.chrome.dev",
            "com.brave.browser",
            "com.microsoft.emmx",
            "com.vivaldi.browser",
        )
        const val FIREFOX_PACKAGE = "org.mozilla.firefox"

        val ANTI_TAMPER_RESTRICTIONS = listOf(
            UserManager.DISALLOW_SAFE_BOOT,
            UserManager.DISALLOW_APPS_CONTROL,
            UserManager.DISALLOW_CONFIG_DATE_TIME,
            UserManager.DISALLOW_ADD_USER,
            UserManager.DISALLOW_INSTALL_UNKNOWN_SOURCES,
            UserManager.DISALLOW_CONFIG_PRIVATE_DNS,
            UserManager.DISALLOW_UNINSTALL_APPS,
        )
    }

    private val dpm: DevicePolicyManager
        get() = context.getSystemService(Context.DEVICE_POLICY_SERVICE) as DevicePolicyManager

    private val admin: ComponentName
        get() = VesperAdminReceiver.componentName(context)

    private var lastSuspendedPackages: Set<String> = emptySet()

    fun isDeviceOwner(): Boolean = runCatching {
        dpm.isDeviceOwnerApp(context.packageName)
    }.getOrDefault(false)

    fun isTailscaleAlwaysOnPinned(): Boolean {
        if (!isDeviceOwner()) return false
        return runCatching {
            dpm.getAlwaysOnVpnPackage(admin) == AndroidAppCatalog.TAILSCALE_PACKAGE
        }.getOrDefault(false)
    }

    /**
     * Applies the hardened Device Owner baseline:
     * - Protects Vesper (and Tailscale if installed) from uninstall
     * - Blocks Safe Mode, Force Stop / Clear Data, clock changes, guest users, sideloaded APKs,
     *   and Private DNS tampering
     * - Enables automatic network time and grants Vesper Lock Task privileges
     */
    fun applyAntiTamperBaseline(pinTailscaleVpn: Boolean) {
        if (!isDeviceOwner()) return

        runCatching { dpm.setUninstallBlocked(admin, context.packageName, true) }
        if (catalog.isTailscaleInstalled()) {
            runCatching { dpm.setUninstallBlocked(admin, AndroidAppCatalog.TAILSCALE_PACKAGE, true) }
        }
        for (restriction in ANTI_TAMPER_RESTRICTIONS) {
            runCatching { dpm.addUserRestriction(admin, restriction) }
                .onFailure { Log.w(TAG, "Could not add restriction $restriction: ${it.message}") }
        }
        runCatching { dpm.setAutoTimeEnabled(admin, true) }
        runCatching { dpm.setAutoTimeZoneEnabled(admin, true) }
        runCatching { dpm.setLockTaskPackages(admin, arrayOf(context.packageName)) }

        if (pinTailscaleVpn && catalog.isTailscaleInstalled()) {
            setTailscaleAlwaysOnVpn(true)
        }
    }

    fun setTailscaleAlwaysOnVpn(enabled: Boolean): Boolean {
        if (!isDeviceOwner()) return false
        return try {
            if (enabled) {
                // lockdownEnabled=false keeps LAN Wi-Fi working when Tailscale reconnects.
                dpm.setAlwaysOnVpnPackage(admin, AndroidAppCatalog.TAILSCALE_PACKAGE, false)
            } else {
                dpm.setAlwaysOnVpnPackage(admin, null, false)
            }
            true
        } catch (e: Exception) {
            Log.w(TAG, "setAlwaysOnVpnPackage($enabled) failed: ${e.message}")
            false
        }
    }

    /**
     * Enforces the latest `SpokeEnforcementStateDto` from `vesper-core` onto Android OS:
     * 1. Suspends blocked apps/browsers (including any newly installed browsers when `blockAllBrowsers` is true).
     * 2. Enables/disables `BrowserBlockedActivity` so links tapped in Mattermost show a clean Vesper notice.
     * 3. Pushes Managed Browser Policies (`URLBlocklist`, SafeSearch, No Incognito, No DoH).
     * 4. Locks Private DNS (DoT) hostname without colliding with Tailscale VPN.
     */
    fun enforceState(state: SpokeEnforcementStateDto) {
        toggleBrowserBlockedStub(state.paired && state.blockAllBrowsers)

        if (!isDeviceOwner()) return

        val desiredBlocked = state.blockedPackages
            .filterNot { catalog.isProtectedPackage(it) }
            .toMutableSet()

        if (state.blockAllBrowsers) {
            desiredBlocked.addAll(
                catalog.discoverBrowserPackages().filterNot { catalog.isProtectedPackage(it) }
            )
        }

        val reasonsByPkg = state.appDecisions.associate { it.packageId to (it.reason ?: "Blocked by Vesper parent policy.") }
        applyPackageSuspensions(desiredBlocked, reasonsByPkg)
        applyManagedBrowserPolicies(
            policy = state.webPolicy,
            blockedDomains = state.effectiveBlockedDomains,
            allowedDomains = state.effectiveAllowedDomains,
        )
        applyPrivateDns(
            hostname = if (state.webPolicy.enabled) state.webPolicy.dnsHostname else null
        )
    }

    /**
     * Called immediately from `PackageInstallReceiver` on `ACTION_PACKAGE_ADDED`.
     * Closes the "download Opera/Firefox from Play Store" bypass within milliseconds.
     */
    fun suspendNewPackageIfBlocked(packageName: String, state: SpokeEnforcementStateDto): Boolean {
        if (!isDeviceOwner() || catalog.isProtectedPackage(packageName)) return false
        val shouldBlock = (state.blockAllBrowsers && catalog.isBrowserPackage(packageName)) ||
            packageName in state.blockedPackages
        if (!shouldBlock) return false
        runCatching {
            dpm.setPackagesSuspended(admin, arrayOf(packageName), true)
            lastSuspendedPackages = lastSuspendedPackages + packageName
        }.onFailure {
            Log.w(TAG, "Failed instant suspend of $packageName: ${it.message}")
            return false
        }
        return true
    }

    private fun applyPackageSuspensions(
        desiredBlocked: Set<String>,
        reasonsByPkg: Map<String, String>,
    ) {
        val toUnsuspend = lastSuspendedPackages - desiredBlocked
        if (toUnsuspend.isNotEmpty()) {
            runCatching {
                dpm.setPackagesSuspended(admin, toUnsuspend.toTypedArray(), false)
            }.onFailure {
                Log.w(TAG, "Unsuspend failed: ${it.message}")
            }
        }

        val toSuspend = desiredBlocked - lastSuspendedPackages
        if (toSuspend.isNotEmpty()) {
            runCatching {
                dpm.setPackagesSuspended(admin, toSuspend.toTypedArray(), true)
            }.onFailure {
                Log.w(TAG, "Suspend failed: ${it.message}")
            }
        }

        // Update user-facing message shown when tapping a suspended app icon.
        if (desiredBlocked.isNotEmpty()) {
            val message = if (desiredBlocked.size == 1) {
                reasonsByPkg[desiredBlocked.first()] ?: "Blocked by Vesper. Open Vesper to ask a parent for more time."
            } else {
                "Blocked by Vesper parent policy. Open Vesper to request access or enter Parent PIN."
            }
            runCatching {
                dpm.setShortSupportMessage(admin, message)
            }
        }
        lastSuspendedPackages = desiredBlocked
    }

    fun toggleBrowserBlockedStub(enabled: Boolean) {
        val comp = ComponentName(context, BrowserBlockedActivity::class.java)
        val desiredState = if (enabled) {
            PackageManager.COMPONENT_ENABLED_STATE_ENABLED
        } else {
            PackageManager.COMPONENT_ENABLED_STATE_DISABLED
        }
        val currentState = context.packageManager.getComponentEnabledSetting(comp)
        if (currentState != desiredState) {
            runCatching {
                context.packageManager.setComponentEnabledSetting(
                    comp,
                    desiredState,
                    PackageManager.DONT_KILL_APP,
                )
            }.onFailure {
                Log.w(TAG, "Could not toggle BrowserBlockedActivity($enabled): ${it.message}")
            }
        }
    }

    fun applyManagedBrowserPolicies(
        policy: WebFilterPolicyDto,
        blockedDomains: List<String>,
        allowedDomains: List<String>,
    ) {
        if (!isDeviceOwner()) return

        val shouldApply = policy.applyBrowserPolicies || blockedDomains.isNotEmpty() || allowedDomains.isNotEmpty()
        val chromiumBundle = Bundle().apply {
            if (shouldApply) {
                if (policy.applyBrowserPolicies && policy.forceSafeSearch) {
                    putBoolean("ForceGoogleSafeSearch", true)
                    putInt("ForceYouTubeRestrict", 1)
                }
                if (policy.applyBrowserPolicies && policy.disableIncognito) {
                    putInt("IncognitoModeAvailability", 1)
                }
                if (policy.blockDohDot) {
                    putString("DnsOverHttpsMode", "off")
                }
                if (blockedDomains.isNotEmpty()) {
                    putStringArray("URLBlocklist", blockedDomains.toTypedArray())
                }
                if (allowedDomains.isNotEmpty()) {
                    putStringArray("URLAllowlist", allowedDomains.toTypedArray())
                }
            }
        }

        for (pkg in CHROMIUM_MANAGED_BROWSERS) {
            runCatching {
                dpm.setApplicationRestrictions(admin, pkg, chromiumBundle)
            }
        }

        // Firefox on Android honors enterprise policy keys under setApplicationRestrictions.
        val firefoxBundle = Bundle().apply {
            if (shouldApply && blockedDomains.isNotEmpty()) {
                val patterns = blockedDomains.map { "*://*.$it/*" } + blockedDomains.map { "*://$it/*" }
                val json = """{"Block":${patterns.joinToString(",", "[", "]") { "\"$it\"" }}}"""
                putString("WebsiteFilter", json)
            }
            if (shouldApply && policy.applyBrowserPolicies && policy.disableIncognito) {
                putBoolean("DisablePrivateBrowsing", true)
            }
            if (shouldApply && policy.blockDohDot) {
                putString("DNSOverHTTPS", """{"Enabled":false,"Locked":true}""")
            }
        }
        runCatching {
            dpm.setApplicationRestrictions(admin, FIREFOX_PACKAGE, firefoxBundle)
        }
    }

    fun applyPrivateDns(hostname: String?) {
        if (!isDeviceOwner()) return
        val clean = hostname?.trim()?.takeIf { it.isNotEmpty() }
        runCatching {
            if (clean != null) {
                val rc = dpm.setGlobalPrivateDnsModeSpecifiedHost(admin, clean)
                if (rc != DevicePolicyManager.PRIVATE_DNS_SET_NO_ERROR) {
                    Log.w(TAG, "setGlobalPrivateDnsModeSpecifiedHost($clean) returned $rc")
                }
            } else {
                dpm.setGlobalPrivateDnsModeOpportunistic(admin)
            }
        }.onFailure {
            Log.w(TAG, "applyPrivateDns($clean) failed: ${it.message}")
        }
    }

    fun lockScreenNow() {
        if (!isDeviceOwner()) return
        runCatching { dpm.lockNow() }
    }

    /**
     * Clean parent-initiated teardown: unsuspends all apps, clears anti-tamper restrictions,
     * reverts Private DNS, unpins Tailscale VPN, and releases Device Owner so the tablet can
     * be handed off or uninstalled cleanly.
     */
    fun decommissionDeviceOwner() {
        toggleBrowserBlockedStub(false)
        if (!isDeviceOwner()) return

        if (lastSuspendedPackages.isNotEmpty()) {
            runCatching { dpm.setPackagesSuspended(admin, lastSuspendedPackages.toTypedArray(), false) }
            lastSuspendedPackages = emptySet()
        }
        val browsers = catalog.discoverBrowserPackages()
        if (browsers.isNotEmpty()) {
            runCatching { dpm.setPackagesSuspended(admin, browsers.toTypedArray(), false) }
        }
        for (pkg in CHROMIUM_MANAGED_BROWSERS + FIREFOX_PACKAGE) {
            runCatching { dpm.setApplicationRestrictions(admin, pkg, Bundle()) }
        }
        runCatching { dpm.setGlobalPrivateDnsModeOpportunistic(admin) }
        runCatching { dpm.setAlwaysOnVpnPackage(admin, null, false) }
        runCatching { dpm.setUninstallBlocked(admin, context.packageName, false) }
        runCatching { dpm.setUninstallBlocked(admin, AndroidAppCatalog.TAILSCALE_PACKAGE, false) }
        for (restriction in ANTI_TAMPER_RESTRICTIONS) {
            runCatching { dpm.clearUserRestriction(admin, restriction) }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            @Suppress("DEPRECATION")
            runCatching { dpm.clearDeviceOwnerApp(context.packageName) }
        }
    }
}
