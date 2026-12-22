package dev.deusvult.vesper.ui

import android.os.Bundle
import androidx.activity.ComponentActivity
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
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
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
 * Enabled automatically by `DeviceOwnerController` whenever `category:browsers` is blocked.
 * When a child taps an external web link inside Mattermost or another approved app while all
 * browsers are suspended, Android routes the `http`/`https` intent here for a clear message
 * plus optional Request Access / Parent PIN unlock.
 */
class BrowserBlockedActivity : ComponentActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val app = application as VesperApp
        val blockedHost = intent?.data?.host ?: intent?.dataString ?: "web link"

        app.core.recordAuditEvent(
            severity = "info",
            action = "app_blocked",
            details = "blocked browser link ($blockedHost) while category:browsers is blocked",
        )

        setContent {
            VesperTheme {
                val live by app.status.collectAsState()
                val scope = rememberCoroutineScope()
                var showPinDialog by remember { mutableStateOf(false) }
                var notice by remember { mutableStateOf<String?>(null) }

                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(VesperColors.Bg)
                        .padding(32.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    Text(
                        text = "WEB BROWSERS BLOCKED",
                        color = VesperColors.Warn,
                        fontSize = 13.sp,
                        fontWeight = FontWeight.Bold,
                        letterSpacing = 2.sp,
                    )
                    Spacer(Modifier.height(10.dp))
                    Text(
                        text = "Browsers aren't allowed on this tablet",
                        color = VesperColors.Fg,
                        fontSize = 24.sp,
                        fontWeight = FontWeight.Bold,
                        textAlign = TextAlign.Center,
                    )
                    Spacer(Modifier.height(8.dp))
                    Text(
                        text = blockedHost,
                        color = VesperColors.Mute,
                        fontSize = 13.sp,
                        fontFamily = FontFamily.Monospace,
                    )
                    Spacer(Modifier.height(22.dp))
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Button(onClick = { finish() }) {
                            Text("Go Back")
                        }
                        OutlinedButton(
                            enabled = live.state.requestEligibility.allowed,
                            onClick = {
                                scope.launch {
                                    val res = withContext(Dispatchers.IO) {
                                        runCatching {
                                            app.core.submitRequest(
                                                "unlock_app",
                                                "category:browsers",
                                                30u,
                                                "Requested link: $blockedHost",
                                            )
                                        }
                                    }
                                    res.onSuccess {
                                        app.refreshStatusSnapshot()
                                        VesperSpokeService.requestImmediateSync(this@BrowserBlockedActivity)
                                        notice = "Asked parent for 30m of browser access."
                                    }.onFailure { notice = it.message }
                                }
                            },
                        ) {
                            Text("Ask Parent")
                        }
                        OutlinedButton(onClick = { showPinDialog = true }) {
                            Text("Parent PIN")
                        }
                    }

                    if (!notice.isNullOrBlank()) {
                        Spacer(Modifier.height(14.dp))
                        Text(notice.orEmpty(), color = VesperColors.Warn, fontSize = 13.sp)
                    }
                }

                if (showPinDialog) {
                    ParentPinUnlockDialog(
                        targetLabel = "Web Browsers",
                        onDismiss = { showPinDialog = false },
                        onUnlock = { pin, mins ->
                            scope.launch {
                                val res = withContext(Dispatchers.IO) {
                                    runCatching {
                                        app.core.verifyParentPinUnlock(pin, mins.toUInt(), "category:browsers")
                                    }
                                }
                                res.onSuccess {
                                    showPinDialog = false
                                    val updated = app.refreshStatusSnapshot()
                                    app.deviceOwner.enforceState(updated)
                                    VesperSpokeService.requestImmediateSync(this@BrowserBlockedActivity)
                                    finish()
                                }.onFailure { notice = it.message }
                            }
                        },
                    )
                }
            }
        }
    }
}
