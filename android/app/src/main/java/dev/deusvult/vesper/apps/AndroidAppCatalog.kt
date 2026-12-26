package dev.deusvult.vesper.apps

import android.app.AppOpsManager
import android.app.usage.UsageEvents
import android.app.usage.UsageStatsManager
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Process
import uniffi.vesper_core.FfiInstalledApp

data class ForegroundAppSample(
    val packageId: String,
    val label: String,
    val category: String?,
)

/**
 * Remembers which app is on screen. Android reports an app once, when it opens, so an app that stays
 * open for an hour has no recent event. [resumedBetween] lists (package, time) pairs for a time range.
 */
class ForegroundTracker(private val resumedBetween: (startMs: Long, endMs: Long) -> List<Pair<String, Long>>) {
    private var current: String? = null
    private var checkedUntilMs: Long? = null

    fun packageAt(nowMs: Long): String? {
        // The first check after a restart looks back a day; later ones overlap because Android can report late.
        val since = checkedUntilMs?.takeIf { it <= nowMs }?.minus(15_000L) ?: (nowMs - 86_400_000L)
        resumedBetween(since, nowMs).maxByOrNull { it.second }?.let { current = it.first }
        checkedUntilMs = nowMs
        return current
    }
}

class AndroidAppCatalog(private val context: Context) {

    companion object {
        const val TAILSCALE_PACKAGE = "com.tailscale.ipn"
        const val PLAY_STORE_PACKAGE = "com.android.vending"

        val KNOWN_BROWSER_PACKAGES = setOf(
            "com.android.chrome",
            "com.chrome.beta",
            "com.chrome.dev",
            "com.chrome.canary",
            "com.sec.android.app.sbrowser",
            "org.mozilla.firefox",
            "org.mozilla.firefox_beta",
            "org.mozilla.fenix",
            "org.mozilla.focus",
            "com.brave.browser",
            "com.microsoft.emmx",
            "com.vivaldi.browser",
            "com.opera.browser",
            "com.opera.mini.native",
            "com.opera.gx",
            "com.duckduckgo.mobile.android",
            "com.kiwibrowser.browser",
            "org.chromium.webview_shell",
            "com.UCMobile.intl",
            "com.cloudmosa.puffinFree",
            "com.ecosia.android",
            "app.vanadium.browser",
            "org.cromite.cromite",
            "us.spotco.fennec_dos",
        )

        val KNOWN_CHAT_PACKAGES = setOf(
            "com.mattermost.rn",
            "com.mattermost.rnbeta",
            "com.discord",
            "com.whatsapp",
            "org.thoughtcrime.securesms",
            "org.telegram.messenger",
            "com.Slack",
            "com.snapchat.android",
            "com.instagram.android",
            "com.facebook.orca",
            "com.zhiliaoapp.musically",
            "com.ss.android.ugc.trill",
            "com.reddit.frontpage",
            "com.twitter.android",
        )

        val PROTECTED_SYSTEM_PACKAGES = setOf(
            "android",
            "com.android.systemui",
            "com.android.settings",
            "com.android.packageinstaller",
            "com.google.android.packageinstaller",
            "com.android.permissioncontroller",
            "com.google.android.permissioncontroller",
            TAILSCALE_PACKAGE,
        )

        fun inferCategory(
            packageName: String,
            androidCategory: Int,
            isBrowser: Boolean,
        ): String? {
            if (isBrowser || packageName in KNOWN_BROWSER_PACKAGES) return "browsers"
            if (androidCategory == ApplicationInfo.CATEGORY_GAME) return "games"
            if (androidCategory == ApplicationInfo.CATEGORY_SOCIAL || packageName in KNOWN_CHAT_PACKAGES) {
                return "chat"
            }
            return null
        }
    }

    private val pm: PackageManager get() = context.packageManager

    fun isTailscaleInstalled(): Boolean {
        return try {
            pm.getApplicationInfo(TAILSCALE_PACKAGE, 0)
            true
        } catch (_: PackageManager.NameNotFoundException) {
            false
        }
    }

    fun hasUsageStatsPermission(): Boolean {
        val appOps = context.getSystemService(Context.APP_OPS_SERVICE) as AppOpsManager
        val mode = appOps.unsafeCheckOpNoThrow(
            AppOpsManager.OPSTR_GET_USAGE_STATS,
            Process.myUid(),
            context.packageName,
        )
        return mode == AppOpsManager.MODE_ALLOWED
    }

    /**
     * Resolves all installed web browsers by probing both HTTP/HTTPS ACTION_VIEW handlers
     * and the known browser package list (excluding Vesper's own BrowserBlockedActivity).
     */
    fun discoverBrowserPackages(): Set<String> {
        val out = mutableSetOf<String>()
        val probe = Intent(Intent.ACTION_VIEW, Uri.parse("https://example.com")).apply {
            addCategory(Intent.CATEGORY_BROWSABLE)
        }
        val flags = PackageManager.MATCH_ALL or PackageManager.MATCH_DISABLED_COMPONENTS
        val resolved = pm.queryIntentActivities(probe, flags)
        for (ri in resolved) {
            val pkg = ri.activityInfo?.packageName ?: continue
            if (pkg != context.packageName && pkg !in PROTECTED_SYSTEM_PACKAGES) {
                out.add(pkg)
            }
        }
        for (pkg in KNOWN_BROWSER_PACKAGES) {
            if (isPackageInstalled(pkg)) {
                out.add(pkg)
            }
        }
        return out
    }

    fun isBrowserPackage(packageName: String): Boolean {
        if (packageName == context.packageName) return false
        if (packageName in KNOWN_BROWSER_PACKAGES) return true
        val probe = Intent(Intent.ACTION_VIEW, Uri.parse("https://example.com")).apply {
            addCategory(Intent.CATEGORY_BROWSABLE)
            setPackage(packageName)
        }
        val matches = pm.queryIntentActivities(probe, PackageManager.MATCH_ALL)
        return matches.isNotEmpty()
    }

    fun isProtectedPackage(packageName: String): Boolean {
        if (packageName == context.packageName || packageName in PROTECTED_SYSTEM_PACKAGES) {
            return true
        }
        val homeIntent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
        val defaultHome = pm.resolveActivity(homeIntent, PackageManager.MATCH_DEFAULT_ONLY)
            ?.activityInfo?.packageName
        if (packageName == defaultHome) {
            return true
        }
        val systemHomePkgs = pm.queryIntentActivities(homeIntent, PackageManager.MATCH_DEFAULT_ONLY)
            .mapNotNull { it.activityInfo?.applicationInfo }
            .filter { (it.flags and (ApplicationInfo.FLAG_SYSTEM or ApplicationInfo.FLAG_UPDATED_SYSTEM_APP)) != 0 }
            .map { it.packageName }
        return packageName in systemHomePkgs
    }

    /**
     * Discovers launchable user apps, installed browsers, and Google Play Store so parents
     * can allow Mattermost, block all browsers, limit games, or gate Play Store installs
     * directly from the Vesper Hub Console.
     */
    fun discoverInstalledApps(): List<FfiInstalledApp> {
        val browsers = discoverBrowserPackages()
        val launcherIntent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val launchablePkgs = pm.queryIntentActivities(launcherIntent, PackageManager.MATCH_ALL)
            .mapNotNull { it.activityInfo?.packageName }
            .toMutableSet()

        launchablePkgs.addAll(browsers)
        if (isPackageInstalled(PLAY_STORE_PACKAGE)) {
            launchablePkgs.add(PLAY_STORE_PACKAGE)
        }

        val apps = mutableListOf<FfiInstalledApp>()
        val seen = HashSet<String>()
        for (pkg in launchablePkgs) {
            if (!seen.add(pkg) || isProtectedPackage(pkg)) continue
            val info = try {
                pm.getApplicationInfo(pkg, 0)
            } catch (_: PackageManager.NameNotFoundException) {
                continue
            }
            val label = pm.getApplicationLabel(info)?.toString()?.trim().orEmpty()
                .ifEmpty { pkg.substringAfterLast('.') }
            val isBrowser = pkg in browsers
            val category = inferCategory(pkg, info.category, isBrowser)
            apps.add(
                FfiInstalledApp(
                    packageId = pkg,
                    label = label,
                    category = category,
                    isBrowser = isBrowser,
                )
            )
        }
        apps.sortBy { it.label.lowercase() }
        return apps
    }

    /** Apps Android reports as suspended, by Vesper or another app, leaving out those Vesper never suspends. */
    fun suspendedPackages(): Set<String> =
        pm.getInstalledApplications(0)
            .filter { it.flags and ApplicationInfo.FLAG_SUSPENDED != 0 }
            .map { it.packageName }
            .filterTo(mutableSetOf()) { it != context.packageName && it !in PROTECTED_SYSTEM_PACKAGES }

    private val foreground = ForegroundTracker { start, end ->
        val usm = context.getSystemService(Context.USAGE_STATS_SERVICE) as? UsageStatsManager
        val events = usm?.queryEvents(start, end)
        val event = UsageEvents.Event()
        buildList {
            while (events != null && events.getNextEvent(event)) {
                if (event.eventType == UsageEvents.Event.ACTIVITY_RESUMED) add(event.packageName to event.timeStamp)
            }
        }
    }

    fun detectForegroundApp(): ForegroundAppSample? {
        if (!hasUsageStatsPermission()) return null
        val pkg = foreground.packageAt(System.currentTimeMillis()) ?: return null
        if (isProtectedPackage(pkg)) return null
        val info = try {
            pm.getApplicationInfo(pkg, 0)
        } catch (_: PackageManager.NameNotFoundException) {
            return ForegroundAppSample(pkg, pkg.substringAfterLast('.'), null)
        }
        val label = pm.getApplicationLabel(info)?.toString()?.trim().orEmpty()
            .ifEmpty { pkg.substringAfterLast('.') }
        val isBrowser = isBrowserPackage(pkg)
        val cat = inferCategory(pkg, info.category, isBrowser)
        return ForegroundAppSample(pkg, label, cat)
    }

    private fun isPackageInstalled(packageName: String): Boolean {
        return try {
            pm.getApplicationInfo(packageName, 0)
            true
        } catch (_: PackageManager.NameNotFoundException) {
            false
        }
    }
}
