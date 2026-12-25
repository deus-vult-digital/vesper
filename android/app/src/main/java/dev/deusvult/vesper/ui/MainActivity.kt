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
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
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
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.deusvult.vesper.BuildConfig
import dev.deusvult.vesper.VesperApp
import dev.deusvult.vesper.model.LiveAppStatus
import dev.deusvult.vesper.sync.LanDiscovery
import dev.deusvult.vesper.sync.SelfUpdater
import dev.deusvult.vesper.sync.VesperSpokeService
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

        val suspendedPkg = intent?.getStringExtra(Intent.EXTRA_PACKAGE_NAME)
        val app = application as VesperApp

        setContent {
            VesperTheme {
                VesperMainScreen(
                    app = app,
                    initialSuspendedPackage = suspendedPkg,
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
    initialSuspendedPackage: String?,
    parentSettingsOpen: MutableState<Boolean>,
    parentPinGateOpen: MutableState<Boolean>,
) {
    val live by app.status.collectAsState()
    val snackbar = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current

    var showParentSettings by parentSettingsOpen
    var showParentPinGate by parentPinGateOpen
    var pinUnlockTarget by remember { mutableStateOf<String?>(initialSuspendedPackage?.let { "android:$it" }) }
    var showPinUnlockDialog by remember { mutableStateOf(false) }
    var showRequestDialog by remember { mutableStateOf(initialSuspendedPackage != null) }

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
                    } else if (!live.state.paired || !live.state.hasParentPin) {
                        showParentSettings = true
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
                scope.launch {
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            app.core.verifyParentPinUnlock(pin, mins.toUInt(), pinUnlockTarget)
                        }
                    }
                    res.onSuccess {
                        showPinUnlockDialog = false
                        val st = app.refreshStatusSnapshot()
                        app.deviceOwner.enforceState(st)
                        VesperSpokeService.requestImmediateSync(context)
                        notify("Granted +${mins}m via Parent PIN.")
                    }.onFailure { notify(it.message ?: "PIN unlock failed") }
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
                scope.launch {
                    val kind = if (pinUnlockTarget != null) "unlock_app" else "more_time"
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            app.core.submitRequest(kind, pinUnlockTarget, mins.toUInt(), note.takeIf { it.isNotBlank() })
                        }
                    }
                    res.onSuccess {
                        showRequestDialog = false
                        app.refreshStatusSnapshot()
                        VesperSpokeService.requestImmediateSync(context)
                        notify("Request sent to parent (+${mins}m).")
                    }.onFailure { notify(it.message ?: "Could not submit request") }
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
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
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

private fun clearPairingCode(app: VesperApp) = app.updateStatus {
    it.copy(pendingPairCode = null, pendingPairHubName = null, pendingPairHubUrl = null)
}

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

    val adbCmd = "adb shell dpm set-device-owner dev.deusvult.vesper/.dpc.VesperAdminReceiver"

    if (!live.isDeviceOwner) {
        Card(colors = CardDefaults.cardColors(containerColor = VesperColors.Panel)) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Step 1 · Activate Device Owner (DPC)", fontWeight = FontWeight.SemiBold, color = VesperColors.Warn)
                Text(
                    "For tamper-proof browser blocking, Lock Task bedtime screens, managed browser policies, and silent updates, run this ADB command once (with Google accounts temporarily removed) or scan a factory-reset QR:",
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
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onClick = {
                        copyToClipboard(context, "Vesper ADB Command", adbCmd)
                        onNotify("Copied ADB command")
                    }) {
                        Text("Copy ADB Command")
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
    }

    Card(colors = CardDefaults.cardColors(containerColor = VesperColors.Panel)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text("Option A · Home Wi-Fi Auto-Discovery (6-Digit Code)", fontWeight = FontWeight.SemiBold, color = VesperColors.Fg)
            Text(
                "Discover your Vesper Hub on Home Wi-Fi and click Claim in the Guardian Console.",
                color = VesperColors.Mute,
                fontSize = 13.sp,
            )
            OutlinedTextField(
                value = childInput,
                onValueChange = { childInput = it },
                label = { Text("Child username (e.g. alex)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            Button(
                enabled = !scanningLan,
                onClick = {
                    scanningLan = true
                    scope.launch {
                        val hubs = withContext(Dispatchers.IO) { LanDiscovery.discoverLanHubs(context) }
                        app.updateStatus { it.copy(discoveredHubs = hubs) }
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
                                            it.copy(
                                                pendingPairCode = out.codeDisplay,
                                                pendingPairHubName = out.hubName,
                                                pendingPairHubUrl = targetHub.hubUrl,
                                            )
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

            if (live.pendingPairCode != null) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(VesperColors.Panel2, RoundedCornerShape(12.dp))
                        .padding(14.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        "Pairing request from ${live.pendingPairHubName ?: "Vesper Hub"}",
                        color = VesperColors.Mute,
                        fontSize = 13.sp,
                    )
                    Text(
                        live.pendingPairCode.orEmpty(),
                        color = VesperColors.Accent,
                        fontSize = 32.sp,
                        fontWeight = FontWeight.Bold,
                        fontFamily = FontFamily.Monospace,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Button(onClick = {
                            val hUrl = live.pendingPairHubUrl ?: return@Button
                            scope.launch {
                                val res = withContext(Dispatchers.IO) {
                                    runCatching {
                                        val body = app.core.buildLocalAcceptJson()
                                        val resp = app.syncClient.postJson("$hUrl/api/pair/local-accept", body)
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
                            val hUrl = live.pendingPairHubUrl ?: return@OutlinedButton
                            scope.launch {
                                withContext(Dispatchers.IO) {
                                    runCatching {
                                        val body = app.core.buildLocalRejectJson()
                                        app.syncClient.postJson("$hUrl/api/pair/local-reject", body)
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
    }

    Card(colors = CardDefaults.cardColors(containerColor = VesperColors.Panel)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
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
                    runCatching {
                        val parsed = app.core.parsePairingQrJson(qrJsonInput)
                        app.core.configureManualPairing(
                            parsed.hubUrl,
                            parsed.syncToken,
                            parsed.deviceName,
                            parsed.childUsername ?: childInput.trim().takeIf { it.isNotEmpty() },
                        )
                    }.onSuccess {
                        app.deviceOwner.applyAntiTamperBaseline(app.prefsPinTailscale)
                        app.refreshStatusSnapshot()
                        VesperSpokeService.requestImmediateSync(context)
                        onNotify("Paired with Hub! Syncing rules now…")
                    }.onFailure { onNotify(it.message ?: "Invalid pairing JSON") }
                },
            ) {
                Text("Pair from JSON")
            }

            HorizontalDivider(color = VesperColors.Panel2)
            Text("Or enter Hub URL & Sync Token manually:", color = VesperColors.Mute, fontSize = 12.sp)
            OutlinedTextField(
                value = hubUrlInput,
                onValueChange = { hubUrlInput = it },
                label = { Text("Hub URL (https://hub.ts.net:8443 or http://192.168.1.x:8480)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = tokenInput,
                onValueChange = { tokenInput = it },
                label = { Text("Sync Token") },
                singleLine = true,
                visualTransformation = PasswordVisualTransformation(),
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = deviceNameInput,
                onValueChange = { deviceNameInput = it },
                label = { Text("Tablet Name") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedButton(onClick = {
                runCatching {
                    app.core.configureManualPairing(
                        hubUrlInput,
                        tokenInput,
                        deviceNameInput.trim().takeIf { it.isNotEmpty() },
                        childInput.trim().takeIf { it.isNotEmpty() },
                    )
                }.onSuccess {
                    app.deviceOwner.applyAntiTamperBaseline(app.prefsPinTailscale)
                    app.refreshStatusSnapshot()
                    VesperSpokeService.requestImmediateSync(context)
                    onNotify("Paired! Syncing with Hub…")
                }.onFailure { onNotify(it.message ?: "Pairing failed") }
            }) {
                Text("Connect Manually")
            }
        }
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
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val st = live.state

    if (st.boundUsername == null && st.availableChildren.isNotEmpty()) {
        Card(colors = CardDefaults.cardColors(containerColor = VesperColors.Panel)) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Select Child for This Tablet", fontWeight = FontWeight.SemiBold, color = VesperColors.Accent)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (uname in st.availableChildren) {
                        Button(onClick = {
                            runCatching { app.core.setBoundChild(uname) }
                                .onSuccess {
                                    val updated = app.refreshStatusSnapshot()
                                    app.deviceOwner.enforceState(updated)
                                    VesperSpokeService.requestImmediateSync(context)
                                }
                                .onFailure { onNotify(it.message ?: "Could not bind child") }
                        }) {
                            Text(uname)
                        }
                    }
                }
            }
        }
        return
    }

    Card(colors = CardDefaults.cardColors(containerColor = VesperColors.Panel)) {
        Column(Modifier.padding(18.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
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

            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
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
    }

    if (st.timeBankMins > 0) {
        Card(colors = CardDefaults.cardColors(containerColor = VesperColors.Panel)) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Earned Time Bank · ${st.timeBankMins}m available", fontWeight = FontWeight.SemiBold, color = VesperColors.Ok)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (chunk in listOf(15, 30).filter { it <= st.timeBankMins }) {
                        Button(
                            colors = ButtonDefaults.buttonColors(containerColor = VesperColors.Ok, contentColor = VesperColors.Bg),
                            onClick = {
                                scope.launch {
                                    val res = withContext(Dispatchers.IO) {
                                        runCatching { app.core.redeemTimeBank(chunk.toUInt()) }
                                    }
                                    res.onSuccess { left ->
                                        val updated = app.refreshStatusSnapshot()
                                        app.deviceOwner.enforceState(updated)
                                        VesperSpokeService.requestImmediateSync(context)
                                        onNotify("Added +${chunk}m from Time Bank (${left}m left)")
                                    }.onFailure { onNotify(it.message ?: "Redeem failed") }
                                }
                            },
                        ) {
                            Text("Redeem +${chunk}m")
                        }
                    }
                }
            }
        }
    }

    val restrictedApps = st.appDecisions.filter { !it.allowed || it.remainingSecs != null }
    if (restrictedApps.isNotEmpty()) {
        Card(colors = CardDefaults.cardColors(containerColor = VesperColors.Panel)) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("App & Browser Rules (${restrictedApps.size})", fontWeight = FontWeight.SemiBold, color = VesperColors.Fg)
                for (appDec in restrictedApps.take(15)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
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

    Card(colors = CardDefaults.cardColors(containerColor = VesperColors.Panel)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text("Parent Tablet Controls", fontSize = 18.sp, fontWeight = FontWeight.Bold, color = VesperColors.Accent)
            Text(
                text = "Hub: ${live.state.hubUrl ?: "Not paired"}\nChild: ${live.state.boundUsername ?: "Unbound"}\nLast sync: ${live.state.lastSyncAt ?: "Pending"}",
                color = VesperColors.Mute,
                fontSize = 12.sp,
                fontFamily = FontFamily.Monospace,
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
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

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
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
                        res.onSuccess { onNotify(it.message) }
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

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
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
fun PinEntryDialog(
    title: String,
    subtitle: String,
    confirmLabel: String,
    onDismiss: () -> Unit,
    onSubmit: (String) -> Unit,
) {
    var pin by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(subtitle, color = VesperColors.Mute, fontSize = 13.sp)
                OutlinedTextField(
                    value = pin,
                    onValueChange = { pin = it },
                    label = { Text("Parent PIN") },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
                )
            }
        },
        confirmButton = {
            Button(enabled = pin.trim().length >= 4, onClick = { onSubmit(pin.trim()) }) {
                Text(confirmLabel)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@Composable
fun ParentPinUnlockDialog(
    targetLabel: String,
    onDismiss: () -> Unit,
    onUnlock: (String, Int) -> Unit,
) {
    var pin by remember { mutableStateOf("") }
    var mins by remember { mutableStateOf(30) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Parent PIN Unlock") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Unlock $targetLabel locally (syncs automatically to Hub).", color = VesperColors.Mute, fontSize = 13.sp)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (m in listOf(15, 30, 60)) {
                        OutlinedButton(
                            onClick = { mins = m },
                            colors = if (mins == m) ButtonDefaults.outlinedButtonColors(
                                containerColor = VesperColors.Accent.copy(alpha = 0.2f),
                            ) else ButtonDefaults.outlinedButtonColors(),
                        ) {
                            Text("+${m}m")
                        }
                    }
                }
                OutlinedTextField(
                    value = pin,
                    onValueChange = { pin = it },
                    label = { Text("Parent PIN") },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
                )
            }
        },
        confirmButton = {
            Button(enabled = pin.trim().length >= 4, onClick = { onUnlock(pin.trim(), mins) }) {
                Text("Unlock +${mins}m")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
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
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (target != null) "Ask to Unlock App" else "Ask for More Time") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (eligibilityMessage != null) {
                    Text(eligibilityMessage, color = VesperColors.Warn, fontSize = 13.sp)
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (m in listOf(15, 30, 60)) {
                        OutlinedButton(
                            onClick = { mins = m },
                            colors = if (mins == m) ButtonDefaults.outlinedButtonColors(
                                containerColor = VesperColors.Accent.copy(alpha = 0.2f),
                            ) else ButtonDefaults.outlinedButtonColors(),
                        ) {
                            Text("+${m}m")
                        }
                    }
                }
                OutlinedTextField(
                    value = note,
                    onValueChange = { note = it },
                    label = { Text("Reason (optional)") },
                    singleLine = true,
                )
            }
        },
        confirmButton = {
            Button(enabled = eligibilityMessage == null, onClick = { onSubmit(mins, note) }) {
                Text("Send Request")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

private fun copyToClipboard(context: Context, label: String, text: String) {
    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    cm.setPrimaryClip(ClipData.newPlainText(label, text))
}
