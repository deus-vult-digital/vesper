package dev.deusvult.vesper.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

val VesperJson = Json {
    ignoreUnknownKeys = true
    isLenient = true
    encodeDefaults = true
}

@Serializable
data class AccessDecisionDto(
    val allowed: Boolean = true,
    @SerialName("active_secs_today") val activeSecsToday: Long = 0,
    @SerialName("daily_limit_secs") val dailyLimitSecs: Long? = null,
    @SerialName("bonus_secs_today") val bonusSecsToday: Long = 0,
    @SerialName("remaining_secs") val remainingSecs: Long? = null,
    @SerialName("lock_reason") val lockReason: String? = null,
    @SerialName("next_allowed") val nextAllowed: String? = null,
    @SerialName("warning_level") val warningLevel: String = "none",
    @SerialName("limited_by_window") val limitedByWindow: Boolean = false,
    @SerialName("window_ends_at") val windowEndsAt: String? = null,
)

@Serializable
data class RequestEligibilityDto(
    val allowed: Boolean = true,
    val reason: String? = null,
    @SerialName("wait_secs") val waitSecs: Long = 0,
    @SerialName("retry_at") val retryAt: String? = null,
    @SerialName("grant_expires_at") val grantExpiresAt: String? = null,
    @SerialName("active_kind") val activeKind: String? = null,
    @SerialName("active_target") val activeTarget: String? = null,
    val message: String? = null,
)

@Serializable
data class EvaluatedPackageDecisionDto(
    @SerialName("package_id") val packageId: String,
    @SerialName("app_key") val appKey: String,
    val label: String,
    val category: String? = null,
    val allowed: Boolean = true,
    @SerialName("used_secs_today") val usedSecsToday: Long = 0,
    @SerialName("remaining_secs") val remainingSecs: Long? = null,
    @SerialName("warning_level") val warningLevel: String = "none",
    val reason: String? = null,
    @SerialName("matched_rule_label") val matchedRuleLabel: String? = null,
    @SerialName("request_target") val requestTarget: String = "",
)

@Serializable
data class WebFilterPolicyDto(
    val enabled: Boolean = false,
    @SerialName("dns_server") val dnsServer: String? = null,
    @SerialName("dns_hostname") val dnsHostname: String? = null,
    @SerialName("block_doh_dot") val blockDohDot: Boolean = true,
    @SerialName("apply_browser_policies") val applyBrowserPolicies: Boolean = false,
    @SerialName("force_safe_search") val forceSafeSearch: Boolean = true,
    @SerialName("disable_incognito") val disableIncognito: Boolean = true,
    @SerialName("disable_devtools") val disableDevtools: Boolean = false,
    @SerialName("blocked_domains") val blockedDomains: List<String> = emptyList(),
    @SerialName("allowed_domains") val allowedDomains: List<String> = emptyList(),
)

@Serializable
data class SpokeEnforcementStateDto(
    val paired: Boolean = false,
    @SerialName("device_id") val deviceId: String = "",
    @SerialName("device_name") val deviceName: String = "Vesper Tablet",
    val platform: String = "android",
    @SerialName("hub_url") val hubUrl: String? = null,
    @SerialName("last_sync_at") val lastSyncAt: String? = null,
    @SerialName("bound_username") val boundUsername: String? = null,
    @SerialName("display_name") val displayName: String? = null,
    @SerialName("available_children") val availableChildren: List<String> = emptyList(),
    @SerialName("has_parent_pin") val hasParentPin: Boolean = false,
    val access: AccessDecisionDto = AccessDecisionDto(),
    @SerialName("focus_active") val focusActive: Boolean = false,
    @SerialName("focus_pause_budget") val focusPauseBudget: Boolean = false,
    @SerialName("focus_reason") val focusReason: String? = null,
    @SerialName("focus_until") val focusUntil: String? = null,
    @SerialName("holiday_today") val holidayToday: Boolean = false,
    @SerialName("time_bank_mins") val timeBankMins: Int = 0,
    @SerialName("request_eligibility") val requestEligibility: RequestEligibilityDto = RequestEligibilityDto(),
    @SerialName("block_all_browsers") val blockAllBrowsers: Boolean = false,
    @SerialName("blocked_packages") val blockedPackages: List<String> = emptyList(),
    @SerialName("app_decisions") val appDecisions: List<EvaluatedPackageDecisionDto> = emptyList(),
    @SerialName("web_policy") val webPolicy: WebFilterPolicyDto = WebFilterPolicyDto(),
    @SerialName("effective_blocked_domains") val effectiveBlockedDomains: List<String> = emptyList(),
    @SerialName("effective_allowed_domains") val effectiveAllowedDomains: List<String> = emptyList(),
)

@Serializable
data class SyncedRequestResolutionDto(
    val id: String,
    val status: String,
    @SerialName("resolved_at") val resolvedAt: String? = null,
    @SerialName("resolved_by") val resolvedBy: String? = null,
)

@Serializable
data class HeartbeatApplyResultDto(
    val state: SpokeEnforcementStateDto,
    @SerialName("redirect_hub_url") val redirectHubUrl: String? = null,
    @SerialName("resolved_requests") val resolvedRequests: List<SyncedRequestResolutionDto> = emptyList(),
    @SerialName("hub_clock_skew_secs") val hubClockSkewSecs: Long = 0,
)

data class DiscoveredHub(
    val deviceName: String,
    val hubUrl: String,
    val transport: String = "lan",
)

data class LiveAppStatus(
    val isDeviceOwner: Boolean = false,
    val hasUsageStatsAccess: Boolean = false,
    val tailscaleInstalled: Boolean = false,
    val tailscalePinned: Boolean = false,
    val state: SpokeEnforcementStateDto = SpokeEnforcementStateDto(),
    val lastSyncError: String? = null,
    val discoveredHubs: List<DiscoveredHub> = emptyList(),
    val pendingPairCode: String? = null,
    val pendingPairHubName: String? = null,
    val pendingPairHubUrl: String? = null,
    val updateStatusMessage: String? = null,
)
