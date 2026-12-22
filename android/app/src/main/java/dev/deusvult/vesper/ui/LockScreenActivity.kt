package dev.deusvult.vesper.ui

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.deusvult.vesper.VesperApp
import dev.deusvult.vesper.sync.VesperSpokeService
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Full-screen Lock Task Mode screen enforced during bedtime, daily limit, or manual parent lock.
 * When Vesper is Device Owner, `startLockTask()` prevents exiting until the Hub grants time,
 * the child redeems earned Time Bank minutes, or a parent enters the offline Parent PIN.
 */
class LockScreenActivity : ComponentActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                // Intentionally blocked while screen time is locked.
            }
        })

        val app = application as VesperApp
        if (app.deviceOwner.isDeviceOwner()) {
            runCatching { startLockTask() }
        }

        setContent {
            VesperTheme {
                val live by app.status.collectAsState()
                val st = live.state
                val scope = rememberCoroutineScope()
                var showPinDialog by remember { mutableStateOf(false) }
                var showReqDialog by remember { mutableStateOf(false) }
                var notice by remember { mutableStateOf<String?>(null) }

                LaunchedEffect(st.access.allowed, st.paired) {
                    if (!st.paired || st.access.allowed) {
                        runCatching { stopLockTask() }
                        finish()
                    }
                }

                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(VesperColors.Bg)
                        .padding(32.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    Text(
                        text = "TIME'S UP",
                        color = VesperColors.Accent,
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Bold,
                        letterSpacing = 3.sp,
                    )
                    Spacer(Modifier.height(10.dp))
                    Text(
                        text = st.displayName ?: st.boundUsername ?: "Screen Time Paused",
                        color = VesperColors.Fg,
                        fontSize = 30.sp,
                        fontWeight = FontWeight.Bold,
                    )
                    Spacer(Modifier.height(10.dp))
                    Text(
                        text = formatLockReason(st.access.lockReason, st.access.nextAllowed),
                        color = VesperColors.Mute,
                        fontSize = 16.sp,
                        textAlign = TextAlign.Center,
                    )
                    Spacer(Modifier.height(24.dp))

                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Button(
                            enabled = st.requestEligibility.allowed,
                            onClick = { showReqDialog = true },
                        ) {
                            Text(if (st.requestEligibility.allowed) "Ask Parent for Time" else "Request Pending / Cooldown")
                        }
                        if (st.timeBankMins >= 15) {
                            Button(
                                colors = ButtonDefaults.buttonColors(containerColor = VesperColors.Ok, contentColor = VesperColors.Bg),
                                onClick = {
                                    scope.launch {
                                        val res = withContext(Dispatchers.IO) {
                                            runCatching { app.core.redeemTimeBank(15u) }
                                        }
                                        res.onSuccess {
                                            app.refreshStatusSnapshot()
                                            VesperSpokeService.requestImmediateSync(this@LockScreenActivity)
                                        }.onFailure { notice = it.message }
                                    }
                                },
                            ) {
                                Text("Use +15m Time Bank")
                            }
                        }
                        OutlinedButton(onClick = { showPinDialog = true }) {
                            Text("Parent PIN")
                        }
                    }

                    val msg = notice ?: st.requestEligibility.takeIf { !it.allowed }?.message
                    if (!msg.isNullOrBlank()) {
                        Spacer(Modifier.height(14.dp))
                        Text(msg, color = VesperColors.Warn, fontSize = 13.sp, textAlign = TextAlign.Center)
                    }
                }

                if (showPinDialog) {
                    ParentPinUnlockDialog(
                        targetLabel = "Tablet Screen Time",
                        onDismiss = { showPinDialog = false },
                        onUnlock = { pin, mins ->
                            scope.launch {
                                val res = withContext(Dispatchers.IO) {
                                    runCatching { app.core.verifyParentPinUnlock(pin, mins.toUInt(), null) }
                                }
                                res.onSuccess {
                                    showPinDialog = false
                                    val updated = app.refreshStatusSnapshot()
                                    app.deviceOwner.enforceState(updated)
                                    VesperSpokeService.requestImmediateSync(this@LockScreenActivity)
                                }.onFailure { notice = it.message }
                            }
                        },
                    )
                }

                if (showReqDialog) {
                    val reqKind = if (st.access.lockReason == "outside_allowed_hours") "downtime_bypass" else "more_time"
                    RequestAccessDialog(
                        target = null,
                        eligibilityMessage = st.requestEligibility.takeIf { !it.allowed }?.message,
                        onDismiss = { showReqDialog = false },
                        onSubmit = { mins, note ->
                            scope.launch {
                                val res = withContext(Dispatchers.IO) {
                                    runCatching {
                                        app.core.submitRequest(reqKind, null, mins.toUInt(), note.takeIf { it.isNotBlank() })
                                    }
                                }
                                res.onSuccess {
                                    showReqDialog = false
                                    app.refreshStatusSnapshot()
                                    VesperSpokeService.requestImmediateSync(this@LockScreenActivity)
                                    notice = "Sent +${mins}m request to parent."
                                }.onFailure { notice = it.message }
                            }
                        },
                    )
                }
            }
        }
    }
}
