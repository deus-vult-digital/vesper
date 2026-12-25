package dev.deusvult.vesper.dpc

import android.app.admin.DevicePolicyManager
import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.os.UserManager
import android.util.Log
import dev.deusvult.vesper.apps.AndroidAppCatalog
import dev.deusvult.vesper.model.SpokeEnforcementStateDto
import dev.deusvult.vesper.model.WebFilterPolicyDto
import dev.deusvult.vesper.ui.BrowserBlockedActivity
import kotlin.concurrent.thread

data class SuspensionChanges(val release: Set<String>, val suspend: Set<String>)

/**
 * What to change so that Vesper suspends exactly [blocked]. [suspended] comes from Android, so it includes
 * apps left suspended before a restart. [released] apps stay suspended because another app wants them so.
 */
fun suspensionChanges(suspended: Set<String>, blocked: Set<String>, released: Set<String>) =
    SuspensionChanges(release = suspended - blocked - released, suspend = blocked - suspended)

/** True when browsers are blocked and no rule or unlock allows one, so web links have nowhere else to go. */
fun showsBrowserBlockedNotice(state: SpokeEnforcementStateDto): Boolean =
    state.paired && state.blockAllBrowsers && state.appDecisions.none { it.category == "browsers" && it.allowed }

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

    /** Apps Vesper released that Android still reports as suspended, because another app suspended them. */
    private var released: Set<String> = emptySet()
    private var lastBrowserPolicies: Any? = null
    private val privateDns = PrivateDnsUpdater(
        nowMs = SystemClock::elapsedRealtime,
        launch = { call -> thread(name = "vesper-private-dns") { call() } },
        set = ::setPrivateDns,
    )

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
    @Synchronized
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
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            runCatching { dpm.setAutoTimeEnabled(admin, true) }
            runCatching { dpm.setAutoTimeZoneEnabled(admin, true) }
        } else {
            @Suppress("DEPRECATION")
            runCatching { dpm.setAutoTimeRequired(admin, true) }
        }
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
     * 1. Suspends blocked apps/browsers and releases the rest.
     * 2. Enables/disables `BrowserBlockedActivity` so links tapped in Mattermost show a clean Vesper notice.
     * 3. Pushes Managed Browser Policies (`URLBlocklist`, SafeSearch, No Incognito, No DoH).
     * 4. Locks Private DNS (DoT) hostname without colliding with Tailscale VPN.
     */
    @Synchronized
    fun enforceState(state: SpokeEnforcementStateDto) {
        toggleBrowserBlockedStub(showsBrowserBlockedNotice(state))

        if (!isDeviceOwner()) return

        val desiredBlocked = state.blockedPackages
            .filterNot { catalog.isProtectedPackage(it) }
            .toSet()

        val reasonsByPkg = state.appDecisions.associate { it.packageId to (it.reason ?: "Blocked by Vesper parent policy.") }
        applyPackageSuspensions(desiredBlocked, reasonsByPkg)
        applyManagedBrowserPolicies(
            policy = state.webPolicy,
            blockedDomains = state.effectiveBlockedDomains,
            allowedDomains = state.effectiveAllowedDomains,
        )
        val dnsHost = if (state.webPolicy.enabled) state.webPolicy.dnsHostname else null
        privateDns.want(dnsHost?.trim()?.takeIf { it.isNotEmpty() })
    }

    private fun applyPackageSuspensions(
        desiredBlocked: Set<String>,
        reasonsByPkg: Map<String, String>,
    ) {
        val suspended = runCatching { catalog.suspendedPackages() }
            .onFailure { Log.w(TAG, "Could not list suspended apps: ${it.message}") }
            .getOrDefault(emptySet())
        val changes = suspensionChanges(suspended, desiredBlocked, released)
        val accepted = changes.release - setSuspended(changes.release, false)
        released = released.intersect(suspended) + accepted - desiredBlocked
        setSuspended(changes.suspend, true)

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
    }

    /** Returns the apps Android did not change. They are tried again on the next tick. */
    private fun setSuspended(packages: Set<String>, suspended: Boolean): Set<String> {
        if (packages.isEmpty()) return emptySet()
        return runCatching {
            dpm.setPackagesSuspended(admin, packages.toTypedArray(), suspended).toSet()
        }.getOrElse {
            Log.w(TAG, "setPackagesSuspended($suspended) failed: ${it.message}")
            packages
        }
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
        val wanted = Triple(policy, blockedDomains, allowedDomains)
        if (!isDeviceOwner() || wanted == lastBrowserPolicies) return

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

        var allApplied = true
        fun restrict(pkg: String, restrictions: Bundle) {
            runCatching { dpm.setApplicationRestrictions(admin, pkg, restrictions) }.onFailure {
                Log.w(TAG, "Browser policy for $pkg failed: ${it.message}")
                allApplied = false
            }
        }
        for (pkg in CHROMIUM_MANAGED_BROWSERS) restrict(pkg, chromiumBundle)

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
        restrict(FIREFOX_PACKAGE, firefoxBundle)
        if (allApplied) lastBrowserPolicies = wanted
    }

    /** Can take minutes when [host] is set, because Android connects to the server first. */
    private fun setPrivateDns(host: String?): Boolean = runCatching {
        val rc = if (host != null) {
            dpm.setGlobalPrivateDnsModeSpecifiedHost(admin, host)
        } else {
            dpm.setGlobalPrivateDnsModeOpportunistic(admin)
        }
        if (rc != DevicePolicyManager.PRIVATE_DNS_SET_NO_ERROR) Log.w(TAG, "Setting Private DNS to $host returned $rc")
        rc == DevicePolicyManager.PRIVATE_DNS_SET_NO_ERROR
    }.getOrElse {
        Log.w(TAG, "Setting Private DNS to $host failed: ${it.message}")
        false
    }

    fun lockScreenNow() {
        if (!isDeviceOwner()) return
        runCatching { dpm.lockNow() }
    }

    /**
     * Clean parent-initiated teardown: unsuspends all apps, clears anti-tamper restrictions,
     * reverts Private DNS, unpins Tailscale VPN, and releases Device Owner so the tablet can
     * be handed off or uninstalled cleanly. Returns false if Vesper is still Device Owner afterwards.
     */
    @Synchronized
    fun decommissionDeviceOwner(): Boolean {
        toggleBrowserBlockedStub(false)
        if (!isDeviceOwner()) return true

        // Only the Device Owner can release these apps, so stay Device Owner unless every one is released.
        val suspended = runCatching { catalog.suspendedPackages() }.getOrNull() ?: return false
        if (setSuspended(suspended, false).isNotEmpty()) return false
        released = emptySet()
        lastBrowserPolicies = null
        for (pkg in CHROMIUM_MANAGED_BROWSERS + FIREFOX_PACKAGE) {
            runCatching { dpm.setApplicationRestrictions(admin, pkg, Bundle()) }
        }
        runCatching { dpm.setAlwaysOnVpnPackage(admin, null, false) }
        runCatching { dpm.setUninstallBlocked(admin, context.packageName, false) }
        runCatching { dpm.setUninstallBlocked(admin, AndroidAppCatalog.TAILSCALE_PACKAGE, false) }
        for (restriction in ANTI_TAMPER_RESTRICTIONS) {
            runCatching { dpm.clearUserRestriction(admin, restriction) }
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            @Suppress("DEPRECATION")
            runCatching { dpm.setAutoTimeRequired(admin, false) }
        }
        // Last, so that a slow earlier call has the least chance to set the old host again.
        privateDns.want(null)
        setPrivateDns(null)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            @Suppress("DEPRECATION")
            runCatching { dpm.clearDeviceOwnerApp(context.packageName) }
        }
        return !isDeviceOwner()
    }
}
