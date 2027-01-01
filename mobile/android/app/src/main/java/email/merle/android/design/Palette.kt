package email.merle.android.design

import androidx.compose.material3.ColorScheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import email.merle.core.Accent
import email.merle.core.Appearance

// The desktop app's palette (docs/DESIGN.md) in Material's roles. Mail lies on `surface`, the white sheet; everything
// around it is `surfaceContainer`, the frame. The accent is `primary`: Aegean, or what was chosen in its place.

/** The colours of [theme], which isn't the system's, with [accent] on what is pressed and what is unread. */
fun colorsOf(theme: Appearance, accent: Accent): ColorScheme {
    val colors = when (theme) {
        Appearance.DARK -> darkColors
        Appearance.DUSK -> duskColors
        Appearance.LIGHT, Appearance.SYSTEM -> lightColors
    }
    val chosen = when (accent) {
        Accent.BLUE -> return colors
        Accent.GREEN -> if (theme.isDark) Color(0xFF4ADE80) else Color(0xFF15803D)
        Accent.ORANGE -> if (theme.isDark) Color(0xFFFB923C) else Color(0xFFC2410C)
    }
    return colors.copy(primary = chosen, secondary = chosen)
}

val lightColors: ColorScheme = lightColorScheme(
    primary = Color(0xFF1F5FA6),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFD2E2F3),
    onPrimaryContainer = Color(0xFF1B558F),
    inversePrimary = Color(0xFF9CC3EE),
    secondary = Color(0xFF1F5FA6),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFE3ECF6),
    onSecondaryContainer = Color(0xFF19202A),
    tertiary = Color(0xFF2E5E4E),
    onTertiary = Color(0xFFFFFFFF),
    tertiaryContainer = Color(0xFFD3E5DC),
    onTertiaryContainer = Color(0xFF2E5E4E),
    background = Color(0xFFF5F7FA),
    onBackground = Color(0xFF19202A),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF19202A),
    surfaceVariant = Color(0xFFEDF1F6),
    onSurfaceVariant = Color(0xFF57616E),
    surfaceTint = Color.Transparent,
    inverseSurface = Color(0xFF19202A),
    inverseOnSurface = Color(0xFFF5F7FA),
    error = Color(0xFFA8202A),
    onError = Color(0xFFFFFFFF),
    errorContainer = Color(0xFFF1D9DC),
    onErrorContainer = Color(0xFF7A1F2B),
    outline = Color(0xFF57616E),
    outlineVariant = Color(0xFFE2E7EE),
    scrim = Color(0xFF19202A),
    surfaceBright = Color(0xFFFFFFFF),
    surfaceDim = Color(0xFFE2E7EE),
    surfaceContainerLowest = Color(0xFFFFFFFF),
    surfaceContainerLow = Color(0xFFF5F7FA),
    surfaceContainer = Color(0xFFF5F7FA),
    surfaceContainerHigh = Color(0xFFEDF1F6),
    surfaceContainerHighest = Color(0xFFE2E7EE),
)

val darkColors: ColorScheme = darkColorScheme(
    primary = Color(0xFF9CC3EE),
    onPrimary = Color(0xFF0B1726),
    primaryContainer = Color(0xFF203A57),
    onPrimaryContainer = Color(0xFFB9D6F5),
    inversePrimary = Color(0xFF1F5FA6),
    secondary = Color(0xFF9CC3EE),
    onSecondary = Color(0xFF0B1726),
    secondaryContainer = Color(0xFF203A57),
    onSecondaryContainer = Color(0xFFECECEE),
    tertiary = Color(0xFF6FB39A),
    onTertiary = Color(0xFF0B1726),
    tertiaryContainer = Color(0xFF1F3B31),
    onTertiaryContainer = Color(0xFFA6D8C4),
    background = Color(0xFF0B0C0E),
    onBackground = Color(0xFFECECEE),
    surface = Color(0xFF131417),
    onSurface = Color(0xFFECECEE),
    surfaceVariant = Color(0xFF1A1C20),
    onSurfaceVariant = Color(0xFF9A9CA3),
    surfaceTint = Color.Transparent,
    inverseSurface = Color(0xFFECECEE),
    inverseOnSurface = Color(0xFF19202A),
    error = Color(0xFFF2A7A7),
    onError = Color(0xFF46242C),
    errorContainer = Color(0xFF46242C),
    onErrorContainer = Color(0xFFEFB9C0),
    outline = Color(0xFF9A9CA3),
    outlineVariant = Color(0xFF24262B),
    scrim = Color(0xFF000000),
    surfaceBright = Color(0xFF24262B),
    surfaceDim = Color(0xFF0B0C0E),
    surfaceContainerLowest = Color(0xFF0B0C0E),
    surfaceContainerLow = Color(0xFF1A1C20),
    surfaceContainer = Color(0xFF0B0C0E),
    surfaceContainerHigh = Color(0xFF1A1C20),
    surfaceContainerHighest = Color(0xFF24262B),
)

/** Bluer and softer than [darkColors]. */
val duskColors: ColorScheme = darkColors.copy(
    primary = Color(0xFF8DB8E8),
    onPrimary = Color(0xFF0E1A2B),
    primaryContainer = Color(0xFF1E3350),
    secondary = Color(0xFF8DB8E8),
    onSecondary = Color(0xFF0E1A2B),
    secondaryContainer = Color(0xFF1E3350),
    onSecondaryContainer = Color(0xFFEFF2F6),
    onTertiary = Color(0xFF0E1A2B),
    background = Color(0xFF0F1318),
    onBackground = Color(0xFFEFF2F6),
    surface = Color(0xFF151A21),
    onSurface = Color(0xFFEFF2F6),
    surfaceVariant = Color(0xFF1B2129),
    onSurfaceVariant = Color(0xFFA0A8B3),
    inverseSurface = Color(0xFFEFF2F6),
    outline = Color(0xFFA0A8B3),
    outlineVariant = Color(0xFF29303A),
    surfaceBright = Color(0xFF29303A),
    surfaceDim = Color(0xFF0F1318),
    surfaceContainerLowest = Color(0xFF0F1318),
    surfaceContainerLow = Color(0xFF1B2129),
    surfaceContainer = Color(0xFF0F1318),
    surfaceContainerHigh = Color(0xFF1B2129),
    surfaceContainerHighest = Color(0xFF29303A),
)

/** The colours Material has no role for. */
@Immutable
data class ExtendedColors(
    /** Something was checked and holds. */
    val ok: Color,
    /** Paper and ink of the four avatars, by `Person.tint`. */
    val avatars: List<Pair<Color, Color>>,
)

val lightExtended = ExtendedColors(
    ok = Color(0xFF2E5E4E),
    avatars = listOf(
        Color(0xFFD3E5DC) to Color(0xFF2E5E4E),
        Color(0xFFF1D9DC) to Color(0xFF7A1F2B),
        Color(0xFFDFE6CF) to Color(0xFF4F552D),
        Color(0xFFD2E2F3) to Color(0xFF1B558F),
    ),
)

val darkExtended = ExtendedColors(
    ok = Color(0xFF6FB39A),
    avatars = listOf(
        Color(0xFF1F3B31) to Color(0xFFA6D8C4),
        Color(0xFF46242C) to Color(0xFFEFB9C0),
        Color(0xFF323A20) to Color(0xFFD0D7A4),
        Color(0xFF203A57) to Color(0xFFB9D6F5),
    ),
)
