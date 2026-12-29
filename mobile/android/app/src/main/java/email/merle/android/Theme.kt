package email.merle.android

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

/** The desktop app's palette (crates/app/src/theme/palette.rs), by Material's role names. */
private val light = lightColorScheme(
    primary = Color(0xFF1F5FA6),
    onPrimary = Color(0xFFFFFFFF),
    background = Color(0xFFFFFFFF),
    onBackground = Color(0xFF19202A),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF19202A),
    onSurfaceVariant = Color(0xFF57616E),
    surfaceContainer = Color(0xFFF5F7FA),
    surfaceContainerHigh = Color(0xFFEDF1F6),
    outlineVariant = Color(0xFFE2E7EE),
    error = Color(0xFFA8202A),
)
private val dark = darkColorScheme(
    primary = Color(0xFF9CC3EE),
    onPrimary = Color(0xFF0B1726),
    background = Color(0xFF131417),
    onBackground = Color(0xFFECECEE),
    surface = Color(0xFF131417),
    onSurface = Color(0xFFECECEE),
    onSurfaceVariant = Color(0xFF9A9CA3),
    surfaceContainer = Color(0xFF1A1C20),
    surfaceContainerHigh = Color(0xFF202227),
    outlineVariant = Color(0xFF24262B),
    error = Color(0xFFF2A7A7),
)

@Composable
fun MerleTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = if (isSystemInDarkTheme()) dark else light, content = content)
}
