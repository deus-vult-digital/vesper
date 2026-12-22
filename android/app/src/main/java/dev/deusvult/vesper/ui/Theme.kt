package dev.deusvult.vesper.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

object VesperColors {
    val Bg = Color(0xFF09080A)
    val Panel = Color(0xFF131113)
    val Panel2 = Color(0xFF1A171A)
    val Surface = Color(0xFF161317)
    val Fg = Color(0xFFF5F0EA)
    val Mute = Color(0xFFAAA29B)
    val Dim = Color(0xFF7C746D)
    val Accent = Color(0xFFFFB020)
    val AccentHot = Color(0xFFFF5A1F)
    val OnAccent = Color(0xFF1B0A05)
    val Ok = Color(0xFF3EE07A)
    val Warn = Color(0xFFFFB020)
    val Danger = Color(0xFFFF5C6C)
    val Plan = Color(0xFF8A7DFF)
}

private val VesperDarkScheme = darkColorScheme(
    primary = VesperColors.Accent,
    onPrimary = VesperColors.OnAccent,
    secondary = VesperColors.AccentHot,
    onSecondary = VesperColors.OnAccent,
    tertiary = VesperColors.Plan,
    background = VesperColors.Bg,
    onBackground = VesperColors.Fg,
    surface = VesperColors.Panel,
    onSurface = VesperColors.Fg,
    surfaceVariant = VesperColors.Panel2,
    onSurfaceVariant = VesperColors.Mute,
    error = VesperColors.Danger,
    onError = VesperColors.Bg,
)

@Composable
fun VesperTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = VesperDarkScheme,
        content = content,
    )
}

fun formatDurationMinutes(secs: Long?): String {
    if (secs == null) return "Unlimited"
    if (secs <= 0L) return "0m"
    val totalMins = (secs + 59L) / 60L
    val hours = totalMins / 60L
    val mins = totalMins % 60L
    return if (hours > 0L) "${hours}h ${mins.toString().padStart(2, '0')}m" else "${mins}m"
}

fun formatLockReason(reason: String?, nextAllowed: String?): String {
    return when (reason) {
        "daily_limit_reached" -> if (nextAllowed != null) {
            "Daily screen time limit reached. Next allowed at $nextAllowed."
        } else {
            "Daily screen time limit reached."
        }
        "outside_allowed_hours" -> if (nextAllowed != null) {
            "Screen time is paused for downtime until $nextAllowed."
        } else {
            "Screen time is paused for downtime."
        }
        "manual_lock" -> "Paused by a parent."
        "disabled" -> "Account access is currently disabled."
        else -> "Screen time paused."
    }
}
