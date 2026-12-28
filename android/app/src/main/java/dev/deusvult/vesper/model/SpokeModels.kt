package dev.deusvult.vesper.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/** The classes below list only the fields Kotlin reads; the rest of the JSON from Rust is ignored. */
val VesperJson = Json {
    ignoreUnknownKeys = true
    isLenient = true
    encodeDefaults = true
}

@Serializable
data class AccessDecisionDto(
    val allowed: Boolean = true,
    @SerialName("active_secs_today") val activeSecsToday: Long = 0,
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
    val message: String? = null,
)

@Serializable
data class EvaluatedPackageDecisionDto(
    @SerialName("package_id") val packageId: String,
    val label: String,
    val category: String? = null,
    val allowed: Boolean = true,
    @SerialName("remaining_secs") val remainingSecs: Long? = null,
    val reason: String? = null,
    @SerialName("request_target") val requestTarget: String = "",
)

@Serializable
data class WebFilterPolicyDto(
    val enabled: Boolean = false,
    @SerialName("dns_hostname") val dnsHostname: String? = null,
    @SerialName("block_doh_dot") val blockDohDot: Boolean = true,
    @SerialName("apply_browser_policies") val applyBrowserPolicies: Boolean = false,
    @SerialName("force_safe_search") val forceSafeSearch: Boolean = true,
    @SerialName("disable_incognito") val disableIncognito: Boolean = true,
)

@Serializable
data class SpokeEnforcementStateDto(
    val paired: Boolean = false,
    @SerialName("device_id") val deviceId: String = "",
    @SerialName("device_name") val deviceName: String = "Vesper Tablet",
    @SerialName("hub_url") val hubUrl: String? = null,
    @SerialName("last_sync_at") val lastSyncAt: String? = null,
    @SerialName("bound_username") val boundUsername: String? = null,
    @SerialName("display_name") val displayName: String? = null,
    @SerialName("available_children") val availableChildren: List<String> = emptyList(),
    @SerialName("has_parent_pin") val hasParentPin: Boolean = false,
    val access: AccessDecisionDto = AccessDecisionDto(),
    @SerialName("focus_active") val focusActive: Boolean = false,
    @SerialName("focus_reason") val focusReason: String? = null,
    @SerialName("holiday_today") val holidayToday: Boolean = false,
    @SerialName("time_bank_mins") val timeBankMins: Int = 0,
    @SerialName("request_eligibility") val requestEligibility: RequestEligibilityDto = RequestEligibilityDto(),
    @SerialName("block_all_browsers") val blockAllBrowsers: Boolean = false,
    @SerialName("blocked_packages") val blockedPackages: List<String> = emptyList(),
    @SerialName("app_decisions") val appDecisions: List<EvaluatedPackageDecisionDto> = emptyList(),
    @SerialName("web_policy") val webPolicy: WebFilterPolicyDto = WebFilterPolicyDto(),
    @SerialName("effective_blocked_domains") val effectiveBlockedDomains: List<String> = emptyList(),
    @SerialName("effective_allowed_domains") val effectiveAllowedDomains: List<String> = emptyList(),
) {
    /** The Hub has children but none is chosen for this tablet, which stays locked until a parent does. */
    val needsChild: Boolean get() = paired && boundUsername == null && availableChildren.isNotEmpty()
}

@Serializable
data class SyncedRequestResolutionDto(
    val status: String,
)

@Serializable
data class HeartbeatApplyResultDto(
    val state: SpokeEnforcementStateDto,
    @SerialName("redirect_hub_url") val redirectHubUrl: String? = null,
    @SerialName("offered_hub") val offeredHub: TrustedHubDto? = null,
    @SerialName("resolved_requests") val resolvedRequests: List<SyncedRequestResolutionDto> = emptyList(),
)

/** A Hub's own key ([pin]) for its home address, which Android can't check any other way. */
@Serializable
data class TrustedHubDto(@SerialName("hub_url") val hubUrl: String, val pin: String)

data class DiscoveredHub(
    val deviceName: String,
    val hubUrl: String,
)

/** A Hub's pairing request waiting for the parent to type [code] there or accept it here. */
data class PendingPair(val code: String, val hubName: String, val hubUrl: String)

data class LiveAppStatus(
    val isDeviceOwner: Boolean = false,
    val hasUsageStatsAccess: Boolean = false,
    val tailscaleInstalled: Boolean = false,
    val tailscalePinned: Boolean = false,
    val state: SpokeEnforcementStateDto = SpokeEnforcementStateDto(),
    val lastSyncError: String? = null,
    val pendingPair: PendingPair? = null,
)
