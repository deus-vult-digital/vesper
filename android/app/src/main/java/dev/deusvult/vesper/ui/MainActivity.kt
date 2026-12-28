package dev.deusvult.vesper.ui

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.deusvult.vesper.BuildConfig
import dev.deusvult.vesper.VesperApp
import dev.deusvult.vesper.model.LiveAppStatus
import dev.deusvult.vesper.model.PendingPair
import dev.deusvult.vesper.model.SpokeEnforcementStateDto
import dev.deusvult.vesper.sync.LanDiscovery
import dev.deusvult.vesper.sync.SelfUpdater
import dev.deusvult.vesper.sync.VesperSpokeService
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.vesper_core.FfiPairPollOutcome
import java.net.URLEncoder

private const val CLAIM_WAIT_MS = 2 * 60_000L

/** How long the Hub accepts a pairing code (`CHALLENGE_TTL_SECS` in daemon/vesperd/src/pair.rs). */
private const val PAIR_CODE_VALID_MS = 5 * 60_000L

class MainActivity : ComponentActivity() {

    private val notifPermLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { /* optional */ }

    private val parentSettingsOpen = mutableStateOf(false)
    private val parentPinGateOpen = mutableStateOf(false)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            notifPermLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        VesperSpokeService.start(this)

        val app = application as VesperApp

        setContent {
            VesperTheme {
                VesperMainScreen(
                    app = app,
                    parentSettingsOpen = parentSettingsOpen,
                    parentPinGateOpen = parentPinGateOpen,
                )
            }
        }
    }

    override fun onResume() {
        super.onResume()
        (application as VesperApp).refreshStatusSnapshot()
    }

    /** Leaving the app locks the parent settings again, so a child who opens it next needs the PIN. */
    override fun onStop() {
        parentSettingsOpen.value = false
        parentPinGateOpen.value = false
        super.onStop()
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun VesperMainScreen(
    app: VesperApp,
    parentSettingsOpen: MutableState<Boolean>,
    parentPinGateOpen: MutableState<Boolean>,
) {
    val live by app.status.collectAsState()
    val snackbar = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()

    var showParentSettings by parentSettingsOpen
    var showParentPinGate by parentPinGateOpen
    var pinUnlockTarget by remember { mutableStateOf<String?>(null) }
    var showPinUnlockDialog by remember { mutableStateOf(false) }
    var showRequestDialog by remember { mutableStateOf(false) }

    val notify: (String) -> Unit = { msg ->
        scope.launch { snackbar.showSnackbar(msg) }
    }

    Scaffold(
        containerColor = VesperColors.Bg,
        snackbarHost = { SnackbarHost(snackbar) },
    ) { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .verticalScroll(rememberScrollState())
                .padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            HeaderBar(
                live = live,
                onOpenParent = {
                    if (showParentSettings) {
                        showParentSettings = false
                    } else if (!live.state.paired) {
                        showParentSettings = true
                    } else if (!live.state.hasParentPin) {
                        notify("Set a Parent PIN on the Hub first. Tablet settings open with it after the next sync.")
                    } else {
                        showParentPinGate = true
                    }
                },
                parentOpen = showParentSettings,
            )

            if (showParentSettings) {
                ParentSettingsCard(
                    app = app,
                    live = live,
                    onNotify = notify,
                    onClose = { showParentSettings = false },
                )
            } else if (!live.state.paired) {
                SetupPairingSection(app = app, live = live, onNotify = notify)
            } else {
                KidDashboardSection(
                    app = app,
                    live = live,
                    onRequestTime = { target ->
                        pinUnlockTarget = target
                        showRequestDialog = true
                    },
                    onPinUnlock = { target ->
                        pinUnlockTarget = target
                        showPinUnlockDialog = true
                    },
                    onNotify = notify,
                )
            }
        }
    }

    if (showParentPinGate) {
        PinEntryDialog(
            title = "Parent PIN Required",
            subtitle = "Enter the household Parent PIN to open tablet settings.",
            confirmLabel = "Unlock Settings",
            onDismiss = { showParentPinGate = false },
            onSubmit = { pin ->
                scope.launch {
                    val ok = withContext(Dispatchers.IO) {
                        runCatching { app.core.verifyParentPinOnly(pin) }
                    }
                    ok.onSuccess { valid ->
                        // If the app was left or the dialog closed during the check, stay locked.
                        if (valid && showParentPinGate) {
                            showParentPinGate = false
                            showParentSettings = true
                        } else if (!valid) {
                            notify("Incorrect Parent PIN.")
                        }
                    }.onFailure { notify(it.message ?: "PIN check failed") }
                }
            },
        )
    }

    if (showPinUnlockDialog) {
        ParentPinUnlockDialog(
            targetLabel = pinUnlockTarget ?: "Screen Time",
            onDismiss = { showPinUnlockDialog = false },
            onUnlock = { pin, mins ->
                scope.runAndSync(
                    app = app,
                    enforce = true,
                    onError = { notify(it ?: "PIN unlock failed") },
                    call = { app.core.verifyParentPinUnlock(pin, mins.toUInt(), pinUnlockTarget) },
                ) {
                    showPinUnlockDialog = false
                    notify("Granted +${mins}m via Parent PIN.")
                }
            },
        )
    }

    if (showRequestDialog) {
        RequestAccessDialog(
            target = pinUnlockTarget,
            eligibilityMessage = live.state.requestEligibility.takeIf { !it.allowed }?.message,
            onDismiss = { showRequestDialog = false },
            onSubmit = { mins, note ->
                val kind = if (pinUnlockTarget != null) "unlock_app" else "more_time"
                scope.runAndSync(
                    app = app,
                    enforce = false,
                    onError = { notify(it ?: "Could not submit request") },
                    call = { app.core.submitRequest(kind, pinUnlockTarget, mins.toUInt(), note.takeIf { it.isNotBlank() }) },
                ) {
                    showRequestDialog = false
                    notify("Request sent to parent (+${mins}m).")
                }
            },
        )
    }
}

@Composable
private fun HeaderBar(
    live: LiveAppStatus,
    onOpenParent: () -> Unit,
    parentOpen: Boolean,
) {
    SpreadRow {
        Column {
            Text(
                text = "VESPER",
                color = VesperColors.Accent,
                fontSize = 22.sp,
                fontWeight = FontWeight.Bold,
                letterSpacing = 2.sp,
            )
            Text(
                text = "${live.state.deviceName} · v${BuildConfig.VERSION_NAME}",
                color = VesperColors.Mute,
                fontSize = 12.sp,
                fontFamily = FontFamily.Monospace,
            )
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            StatusChip(
                label = if (live.isDeviceOwner) "Device Owner" else "Unprovisioned",
                color = if (live.isDeviceOwner) VesperColors.Ok else VesperColors.Warn,
            )
            OutlinedButton(onClick = onOpenParent) {
                Text(if (parentOpen) "Done" else "Parent")
            }
        }
    }
}

@Composable
private fun StatusChip(label: String, color: Color) {
    Text(
        text = label,
        color = color,
        fontSize = 11.sp,
        fontWeight = FontWeight.SemiBold,
        modifier = Modifier
            .background(color.copy(alpha = 0.14f), RoundedCornerShape(999.dp))
            .padding(horizontal = 10.dp, vertical = 4.dp),
    )
}

private fun clearPairingCode(app: VesperApp) = app.updateStatus { it.copy(pendingPair = null) }

@Composable
private fun PanelCard(padding: Dp = 16.dp, spacing: Dp = 10.dp, content: @Composable ColumnScope.() -> Unit) {
    Card(colors = CardDefaults.cardColors(containerColor = VesperColors.Panel)) {
        Column(Modifier.padding(padding), verticalArrangement = Arrangement.spacedBy(spacing), content = content)
    }
}

/** Puts its first item at the left edge and its last at the right. */
@Composable
private fun SpreadRow(content: @Composable RowScope.() -> Unit) = Row(
    modifier = Modifier.fillMaxWidth(),
    horizontalArrangement = Arrangement.SpaceBetween,
    verticalAlignment = Alignment.CenterVertically,
    content = content,
)

@Composable
private fun LineField(label: String, value: String, secret: Boolean = false, onChange: (String) -> Unit) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(label) },
        singleLine = true,
        visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
        modifier = Modifier.fillMaxWidth(),
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SetupPairingSection(
    app: VesperApp,
    live: LiveAppStatus,
    onNotify: (String) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    var qrJsonInput by remember { mutableStateOf("") }
    var hubUrlInput by remember { mutableStateOf("") }
    var tokenInput by remember { mutableStateOf("") }
    var childInput by remember { mutableStateOf("") }
    var deviceNameInput by remember { mutableStateOf(live.state.deviceName) }
    var scanningLan by remember { mutableStateOf(false) }

    fun pairManually(success: String, failure: String, configure: () -> Unit) {
        runCatching(configure).onSuccess {
            app.deviceOwner.applyAntiTamperBaseline(app.prefsPinTailscale)
            app.refreshStatusSnapshot()
            VesperSpokeService.requestImmediateSync(context)
            onNotify(success)
        }.onFailure { onNotify(it.message ?: failure) }
    }

    val adbCmd = "adb shell dpm set-device-owner dev.deusvult.vesper/.dpc.VesperAdminReceiver\n" +
        "adb shell appops set dev.deusvult.vesper GET_USAGE_STATS allow"

    if (!live.isDeviceOwner) {
        PanelCard(spacing = 8.dp) {
            Text("Step 1 · Activate Device Owner (DPC)", fontWeight = FontWeight.SemiBold, color = VesperColors.Warn)
            Text(
                "For tamper-proof browser blocking, Lock Task bedtime screens, managed browser policies, and silent updates, run these ADB commands once (with Google accounts temporarily removed) or scan a factory-reset QR:",
                color = VesperColors.Mute,
                fontSize = 13.sp,
            )
            Text(
                text = adbCmd,
                color = VesperColors.Fg,
                fontFamily = FontFamily.Monospace,
                fontSize = 12.sp,
                modifier = Modifier
                    .fillMaxWidth()
                    .background(VesperColors.Bg, RoundedCornerShape(8.dp))
                    .padding(10.dp),
            )
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(onClick = {
                    copyToClipboard(context, "Vesper ADB commands", adbCmd)
                    onNotify("Copied ADB commands")
                }) {
                    Text("Copy ADB Commands")
                }
                if (!live.hasUsageStatsAccess) {
                    OutlinedButton(onClick = {
                        context.startActivity(Intent(Settings.ACTION_USAGE_ACCESS_SETTINGS))
                    }) {
                        Text("Grant Usage Access")
                    }
                }
            }
        }
    }

    PanelCard {
        Text("Option A · Home Wi-Fi Auto-Discovery (6-Digit Code)", fontWeight = FontWeight.SemiBold, color = VesperColors.Fg)
        Text(
            "Discover your Vesper Hub on Home Wi-Fi and click Claim in the Guardian Console.",
            color = VesperColors.Mute,
            fontSize = 13.sp,
        )
        LineField("Child username (e.g. alex)", childInput) { childInput = it }
        Button(
            enabled = !scanningLan,
            onClick = {
                scanningLan = true
                scope.launch {
                    val hubs = withContext(Dispatchers.IO) { LanDiscovery.discoverLanHubs(context) }
                    if (hubs.isEmpty()) {
                        scanningLan = false
                        onNotify("No Hub found on Home Wi-Fi (port 8481). Enable LAN in Hub or paste Pairing JSON below.")
                        return@launch
                    }
                    val targetHub = hubs.first()
                    val lanIp = LanDiscovery.localLanIpv4()
                    app.core.resetPairingSession()
                    val nonce = app.core.pairingNonce()
                    val devId = live.state.deviceId
                    onNotify("Found ${targetHub.deviceName} — click Claim in Hub Console")

                    // Announce and poll until approved. Once the Hub asks for a code, keep going while it is valid.
                    var deadlineMs = SystemClock.elapsedRealtime() + CLAIM_WAIT_MS
                    try {
                        while (SystemClock.elapsedRealtime() < deadlineMs) {
                            val result = withContext(Dispatchers.IO) {
                                // Any device on the LAN can answer, so a bad reply only means trying again.
                                runCatching {
                                    val announceJson = app.core.buildPairAnnounceJson(
                                        "lan",
                                        lanIp,
                                        childInput.trim().takeIf { it.isNotEmpty() },
                                        null,
                                    )
                                    runCatching {
                                        app.syncClient.postJson("${targetHub.hubUrl}/api/pair/announce", announceJson)
                                    }
                                    val pollUrl = "${targetHub.hubUrl}/api/pair/poll?device_id=${URLEncoder.encode(devId, "UTF-8")}&nonce=$nonce"
                                    app.core.handlePairPollJson(app.syncClient.getJson(pollUrl)).also {
                                        if (it is FfiPairPollOutcome.Approved) {
                                            app.deviceOwner.applyAntiTamperBaseline(app.prefsPinTailscale)
                                        }
                                    }
                                }
                            }
                            when (val out = result.getOrNull()) {
                                is FfiPairPollOutcome.Challenge -> {
                                    deadlineMs = SystemClock.elapsedRealtime() + PAIR_CODE_VALID_MS
                                    app.updateStatus {
                                        it.copy(pendingPair = PendingPair(out.codeDisplay, out.hubName, targetHub.hubUrl))
                                    }
                                }
                                is FfiPairPollOutcome.Approved -> {
                                    // No suspension in here: refreshing removes this screen, which cancels this coroutine.
                                    app.refreshStatusSnapshot()
                                    VesperSpokeService.requestImmediateSync(context)
                                    onNotify("Paired with ${out.hubUrl}!")
                                    return@launch
                                }
                                else -> {}
                            }
                            delay(3_000L)
                        }
                        onNotify("Pairing timed out. Scan again to get a new code.")
                    } finally {
                        // The code only works while this loop is polling.
                        scanningLan = false
                        clearPairingCode(app)
                    }
                }
            },
        ) {
            Text(if (scanningLan) "Listening for Hub Claim…" else "Scan Home Wi-Fi for Hub")
        }

        live.pendingPair?.let { pending ->
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(VesperColors.Panel2, RoundedCornerShape(12.dp))
                    .padding(14.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    "Pairing request from ${pending.hubName}",
                    color = VesperColors.Mute,
                    fontSize = 13.sp,
                )
                Text(
                    pending.code,
                    color = VesperColors.Accent,
                    fontSize = 32.sp,
                    fontWeight = FontWeight.Bold,
                    fontFamily = FontFamily.Monospace,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Button(onClick = {
                        scope.launch {
                            val res = withContext(Dispatchers.IO) {
                                runCatching {
                                    val body = app.core.buildLocalAcceptJson()
                                    val resp = app.syncClient.postJson("${pending.hubUrl}/api/pair/local-accept", body)
                                    app.core.handlePairPollJson(resp)
                                    app.deviceOwner.applyAntiTamperBaseline(app.prefsPinTailscale)
                                }
                            }
                            res.onSuccess {
                                app.refreshStatusSnapshot()
                                VesperSpokeService.requestImmediateSync(context)
                                clearPairingCode(app)
                                onNotify("Pairing accepted!")
                            }.onFailure { onNotify(it.message ?: "Local accept failed") }
                        }
                    }) {
                        Text("Accept Here")
                    }
                    OutlinedButton(onClick = {
                        scope.launch {
                            withContext(Dispatchers.IO) {
                                runCatching {
                                    val body = app.core.buildLocalRejectJson()
                                    app.syncClient.postJson("${pending.hubUrl}/api/pair/local-reject", body)
                                }
                            }
                            clearPairingCode(app)
                        }
                    }) {
                        Text("Decline")
                    }
                }
            }
        }
    }

    PanelCard {
        Text("Option B · Paste Tablet Pairing JSON (Tailscale or LAN)", fontWeight = FontWeight.SemiBold, color = VesperColors.Fg)
        Text(
            "Copy the Tablet Pairing JSON from Hub Console → Setup → Kid's Computers → Manual Pairing.",
            color = VesperColors.Mute,
            fontSize = 13.sp,
        )
        OutlinedTextField(
            value = qrJsonInput,
            onValueChange = { qrJsonInput = it },
            label = { Text("Paste Pairing JSON") },
            maxLines = 4,
            modifier = Modifier.fillMaxWidth(),
        )
        Button(
            onClick = {
                pairManually("Paired with Hub! Syncing rules now…", "Invalid pairing JSON") {
                    val parsed = app.core.parsePairingQrJson(qrJsonInput)
                    app.core.configureManualPairing(
                        parsed.hubUrl,
                        parsed.syncToken,
                        parsed.deviceName,
                        parsed.childUsername ?: childInput.trim().takeIf { it.isNotEmpty() },
                    )
                }
            },
        ) {
            Text("Pair from JSON")
        }

        HorizontalDivider(color = VesperColors.Panel2)
        Text("Or enter Hub URL & Sync Token manually:", color = VesperColors.Mute, fontSize = 12.sp)
        LineField("Hub URL (https://hub.ts.net:8443 or http://192.168.1.x:8480)", hubUrlInput) { hubUrlInput = it }
        LineField("Sync Token", tokenInput, secret = true) { tokenInput = it }
        LineField("Tablet Name", deviceNameInput) { deviceNameInput = it }
        OutlinedButton(onClick = {
            pairManually("Paired! Syncing with Hub…", "Pairing failed") {
                app.core.configureManualPairing(
                    hubUrlInput,
                    tokenInput,
                    deviceNameInput.trim().takeIf { it.isNotEmpty() },
                    childInput.trim().takeIf { it.isNotEmpty() },
                )
            }
        }) {
            Text("Connect Manually")
        }
    }
}

/** Asks which child uses this tablet. The child holding it must not decide that, so it takes the Parent PIN once the Hub has one. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ChildPicker(app: VesperApp, st: SpokeEnforcementStateDto, onError: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    var chosen by remember { mutableStateOf<String?>(null) }

    fun choose(username: String, pin: String?) = scope.runAndSync(
        app = app,
        enforce = true,
        onError = { onError(it ?: "Could not choose the child") },
        call = {
            if (pin != null && !app.core.verifyParentPinOnly(pin)) error("Incorrect Parent PIN.")
            app.core.setBoundChild(username)
        },
    ) { chosen = null }

    PanelCard {
        Text("Who uses this tablet?", fontWeight = FontWeight.SemiBold, color = VesperColors.Accent)
        Text("The tablet stays locked until a parent chooses.", color = VesperColors.Mute, fontSize = 13.sp)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (uname in st.availableChildren) {
                Button(onClick = { if (st.hasParentPin) chosen = uname else choose(uname, null) }) { Text(uname) }
            }
        }
    }

    chosen?.let { username ->
        PinEntryDialog(
            title = "Parent PIN Required",
            subtitle = "Enter the household Parent PIN to set this tablet up for $username.",
            confirmLabel = "Choose $username",
            onDismiss = { chosen = null },
            onSubmit = { choose(username, it) },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun KidDashboardSection(
    app: VesperApp,
    live: LiveAppStatus,
    onRequestTime: (String?) -> Unit,
    onPinUnlock: (String?) -> Unit,
    onNotify: (String) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val st = live.state

    if (st.needsChild) {
        ChildPicker(app, st) { onNotify(it) }
        return
    }

    if (!live.hasUsageStatsAccess) {
        val context = LocalContext.current
        PanelCard {
            Text("App time can't be counted", fontWeight = FontWeight.SemiBold, color = VesperColors.Warn)
            Text(
                "Apps with a time limit stay closed until a parent turns on Usage access for Vesper.",
                color = VesperColors.Mute,
                fontSize = 13.sp,
            )
            OutlinedButton(onClick = { context.startActivity(Intent(Settings.ACTION_USAGE_ACCESS_SETTINGS)) }) {
                Text("Open Usage access")
            }
        }
    }

    PanelCard(padding = 18.dp) {
        SpreadRow {
            Column {
                Text(
                    text = st.displayName ?: st.boundUsername ?: "Syncing child…",
                    fontSize = 20.sp,
                    fontWeight = FontWeight.Bold,
                    color = VesperColors.Fg,
                )
                Text(
                    text = if (st.access.allowed) "Active today: ${formatDurationMinutes(st.access.activeSecsToday)}"
                    else formatLockReason(st.access.lockReason, st.access.nextAllowed),
                    color = if (st.access.allowed) VesperColors.Mute else VesperColors.Danger,
                    fontSize = 13.sp,
                )
            }
            Text(
                text = if (st.access.allowed) formatDurationMinutes(st.access.remainingSecs) else "LOCKED",
                fontSize = 26.sp,
                fontWeight = FontWeight.Bold,
                fontFamily = FontFamily.Monospace,
                color = if (st.access.allowed) VesperColors.Ok else VesperColors.Danger,
            )
        }

        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            if (st.blockAllBrowsers) {
                StatusChip("Web Browsers Blocked", VesperColors.Warn)
            }
            if (st.focusActive) {
                StatusChip("Focus Mode: ${st.focusReason ?: "Active"}", VesperColors.Plan)
            }
            if (st.holidayToday) {
                StatusChip("No School Today", VesperColors.Ok)
            }
            if (st.access.windowEndsAt != null) {
                StatusChip("Bedtime ${st.access.windowEndsAt}", VesperColors.Mute)
            }
            if (!st.webPolicy.dnsHostname.isNullOrBlank()) {
                StatusChip("Private DNS Active", VesperColors.Plan)
            }
        }

        FlowRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Button(
                enabled = st.requestEligibility.allowed,
                onClick = { onRequestTime(null) },
            ) {
                Text(if (st.requestEligibility.allowed) "Ask for More Time" else "Request Cooldown")
            }
            OutlinedButton(onClick = { onPinUnlock(null) }) {
                Text("Parent PIN")
            }
        }

        if (!st.requestEligibility.allowed && !st.requestEligibility.message.isNullOrBlank()) {
            Text(
                text = st.requestEligibility.message.orEmpty(),
                color = VesperColors.Warn,
                fontSize = 12.sp,
            )
        }
    }

    if (st.timeBankMins > 0) {
        PanelCard {
            Text("Earned Time Bank · ${st.timeBankMins}m available", fontWeight = FontWeight.SemiBold, color = VesperColors.Ok)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (chunk in listOf(15, 30).filter { it <= st.timeBankMins }) {
                    Button(
                        colors = ButtonDefaults.buttonColors(containerColor = VesperColors.Ok, contentColor = VesperColors.Bg),
                        onClick = {
                            scope.runAndSync(
                                app = app,
                                enforce = true,
                                onError = { onNotify(it ?: "Redeem failed") },
                                call = { app.core.redeemTimeBank(chunk.toUInt()) },
                            ) { left -> onNotify("Added +${chunk}m from Time Bank (${left}m left)") }
                        },
                    ) {
                        Text("Redeem +${chunk}m")
                    }
                }
            }
        }
    }

    val restrictedApps = st.appDecisions.filter { !it.allowed || it.remainingSecs != null }
    if (restrictedApps.isNotEmpty()) {
        PanelCard {
            Text("App & Browser Rules (${restrictedApps.size})", fontWeight = FontWeight.SemiBold, color = VesperColors.Fg)
            for (appDec in restrictedApps.take(15)) {
                SpreadRow {
                    Column(Modifier.weight(1f)) {
                        Text(appDec.label, color = VesperColors.Fg, fontWeight = FontWeight.Medium)
                        Text(
                            text = if (!appDec.allowed) (appDec.reason ?: "Blocked")
                            else "${formatDurationMinutes(appDec.remainingSecs)} remaining",
                            color = if (!appDec.allowed) VesperColors.Danger else VesperColors.Mute,
                            fontSize = 12.sp,
                        )
                    }
                    if (!appDec.allowed) {
                        TextButton(
                            enabled = st.requestEligibility.allowed,
                            onClick = { onRequestTime(appDec.requestTarget) },
                        ) {
                            Text("Ask")
                        }
                    }
                }
            }
        }
    }

    if (!live.lastSyncError.isNullOrBlank()) {
        Text(
            text = "Offline mode (last sync error: ${live.lastSyncError})",
            color = VesperColors.Warn,
            fontSize = 12.sp,
            fontFamily = FontFamily.Monospace,
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ParentSettingsCard(
    app: VesperApp,
    live: LiveAppStatus,
    onNotify: (String) -> Unit,
    onClose: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var confirmDecommission by remember { mutableStateOf(false) }

    PanelCard(spacing = 12.dp) {
        Text("Parent Tablet Controls", fontSize = 18.sp, fontWeight = FontWeight.Bold, color = VesperColors.Accent)
        Text(
            text = "Hub: ${live.state.hubUrl ?: "Not paired"}\nChild: ${live.state.boundUsername ?: "Unbound"}\nLast sync: ${live.state.lastSyncAt ?: "Pending"}",
            color = VesperColors.Mute,
            fontSize = 12.sp,
            fontFamily = FontFamily.Monospace,
        )

        SpreadRow {
            Column(Modifier.weight(1f)) {
                Text("Pin Tailscale Always-On VPN", color = VesperColors.Fg)
                Text(
                    if (live.tailscaleInstalled) "Keeps Tailscale connected away from Home Wi-Fi (uses Private DNS so VPN never collides)."
                    else "Install Tailscale first to enable off-LAN sync.",
                    color = VesperColors.Mute,
                    fontSize = 12.sp,
                )
            }
            Switch(
                checked = live.tailscalePinned,
                enabled = live.isDeviceOwner && live.tailscaleInstalled,
                onCheckedChange = { enabled ->
                    val ok = app.deviceOwner.setTailscaleAlwaysOnVpn(enabled)
                    if (ok) {
                        app.prefsPinTailscale = enabled
                        onNotify(if (enabled) "Tailscale VPN pinned always-on" else "Tailscale VPN unpinned")
                    } else {
                        onNotify("Could not update Tailscale always-on VPN")
                    }
                },
            )
        }

        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = {
                VesperSpokeService.requestImmediateSync(context)
                onNotify("Syncing with Hub…")
            }) {
                Text("Sync Now")
            }
            OutlinedButton(onClick = {
                scope.launch {
                    val res = withContext(Dispatchers.IO) {
                        runCatching { SelfUpdater.checkAndInstallIfNewer(context, live.isDeviceOwner) }
                    }
                    res.onSuccess { onNotify(it) }
                        .onFailure { onNotify("Update check failed: ${it.message}") }
                }
            }) {
                Text("Check APK Update")
            }
        }

        if (!live.hasUsageStatsAccess) {
            OutlinedButton(onClick = {
                context.startActivity(Intent(Settings.ACTION_USAGE_ACCESS_SETTINGS))
            }) {
                Text("Grant Usage Stats Permission")
            }
        }

        HorizontalDivider(color = VesperColors.Panel2)

        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (live.state.paired) {
                OutlinedButton(onClick = {
                    runCatching { app.core.unpair() }
                        .onSuccess {
                            app.deviceOwner.toggleBrowserBlockedStub(false)
                            app.refreshStatusSnapshot()
                            onClose()
                            onNotify("Tablet unpaired from Hub.")
                        }
                }) {
                    Text("Unpair Hub", color = VesperColors.Warn)
                }
            }
            if (live.isDeviceOwner) {
                OutlinedButton(onClick = { confirmDecommission = true }) {
                    Text("Release Device Owner", color = VesperColors.Danger)
                }
            }
        }
    }

    if (confirmDecommission) {
        AlertDialog(
            onDismissRequest = { confirmDecommission = false },
            title = { Text("Release Device Owner?") },
            text = { Text("This removes all Vesper restrictions, unsuspends all apps/browsers, and allows Vesper to be uninstalled.") },
            confirmButton = {
                Button(
                    colors = ButtonDefaults.buttonColors(containerColor = VesperColors.Danger),
                    onClick = {
                        confirmDecommission = false
                        scope.launch {
                            val released = withContext(Dispatchers.IO) {
                                app.deviceOwner.decommissionDeviceOwner().also { app.refreshStatusSnapshot() }
                            }
                            onNotify(if (released) "Device Owner released." else "Android refused part of the release. Try again.")
                        }
                    },
                ) {
                    Text("Release")
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmDecommission = false }) { Text("Cancel") }
            },
        )
    }
}

@Composable
private fun VesperDialog(
    title: String,
    confirmLabel: String,
    confirmEnabled: Boolean,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
    spacing: Dp = 10.dp,
    content: @Composable ColumnScope.() -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { Column(verticalArrangement = Arrangement.spacedBy(spacing), content = content) },
        confirmButton = {
            Button(enabled = confirmEnabled, onClick = onConfirm) {
                Text(confirmLabel)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@Composable
private fun PinField(pin: String, onChange: (String) -> Unit) {
    OutlinedTextField(
        value = pin,
        onValueChange = onChange,
        label = { Text("Parent PIN") },
        singleLine = true,
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MinutesPicker(selected: Int, onSelect: (Int) -> Unit) {
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        for (m in listOf(15, 30, 60)) {
            OutlinedButton(
                onClick = { onSelect(m) },
                colors = if (selected == m) ButtonDefaults.outlinedButtonColors(
                    containerColor = VesperColors.Accent.copy(alpha = 0.2f),
                ) else ButtonDefaults.outlinedButtonColors(),
            ) {
                Text("+${m}m")
            }
        }
    }
}

@Composable
fun PinEntryDialog(
    title: String,
    subtitle: String,
    confirmLabel: String,
    onDismiss: () -> Unit,
    onSubmit: (String) -> Unit,
) {
    var pin by remember { mutableStateOf("") }
    VesperDialog(
        title = title,
        confirmLabel = confirmLabel,
        confirmEnabled = pin.trim().length >= 4,
        onDismiss = onDismiss,
        onConfirm = { onSubmit(pin.trim()) },
        spacing = 8.dp,
    ) {
        Text(subtitle, color = VesperColors.Mute, fontSize = 13.sp)
        PinField(pin) { pin = it }
    }
}

@Composable
fun ParentPinUnlockDialog(
    targetLabel: String,
    onDismiss: () -> Unit,
    onUnlock: (String, Int) -> Unit,
) {
    var pin by remember { mutableStateOf("") }
    var mins by remember { mutableStateOf(30) }
    VesperDialog(
        title = "Parent PIN Unlock",
        confirmLabel = "Unlock +${mins}m",
        confirmEnabled = pin.trim().length >= 4,
        onDismiss = onDismiss,
        onConfirm = { onUnlock(pin.trim(), mins) },
    ) {
        Text("Unlock $targetLabel locally (syncs automatically to Hub).", color = VesperColors.Mute, fontSize = 13.sp)
        MinutesPicker(mins) { mins = it }
        PinField(pin) { pin = it }
    }
}

@Composable
fun RequestAccessDialog(
    target: String?,
    eligibilityMessage: String?,
    onDismiss: () -> Unit,
    onSubmit: (Int, String) -> Unit,
) {
    var mins by remember { mutableStateOf(30) }
    var note by remember { mutableStateOf("") }
    VesperDialog(
        title = if (target != null) "Ask to Unlock App" else "Ask for More Time",
        confirmLabel = "Send Request",
        confirmEnabled = eligibilityMessage == null,
        onDismiss = onDismiss,
        onConfirm = { onSubmit(mins, note) },
    ) {
        if (eligibilityMessage != null) {
            Text(eligibilityMessage, color = VesperColors.Warn, fontSize = 13.sp)
        }
        MinutesPicker(mins) { mins = it }
        OutlinedTextField(
            value = note,
            onValueChange = { note = it },
            label = { Text("Reason (optional)") },
            singleLine = true,
        )
    }
}

/**
 * Runs a blocking [call] off the main thread, then shows the new state, enforces it if [enforce] is set, and
 * syncs. Nothing suspends after [call]: the new state can close the screen that owns this scope.
 */
fun <T> CoroutineScope.runAndSync(
    app: VesperApp,
    enforce: Boolean,
    onError: (String?) -> Unit,
    call: () -> T,
    onSuccess: (T) -> Unit,
) = launch {
    withContext(Dispatchers.IO) { runCatching(call) }
        .onSuccess {
            val updated = app.refreshStatusSnapshot()
            if (enforce) app.deviceOwner.enforceState(updated)
            VesperSpokeService.requestImmediateSync(app)
            onSuccess(it)
        }
        .onFailure { onError(it.message) }
}

private fun copyToClipboard(context: Context, label: String, text: String) {
    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    cm.setPrimaryClip(ClipData.newPlainText(label, text))
}
