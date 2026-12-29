package email.merle.android

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

/** The desktop app's palette (docs/DESIGN.md), by its names. */
@Immutable
data class Palette(
    /** Behind everything; controls sit on it. */
    val frame: Color,
    /** What is read: a letter, a bottom sheet. */
    val sheet: Color,
    val raised: Color,
    val field: Color,
    val line: Color,
    val ink: Color,
    val mute: Color,
    val selected: Color,
    /** Aegean, Merle's only accent. */
    val cta: Color,
    val ctaInk: Color,
    val ok: Color,
    val failed: Color,
    val scrim: Color,
    /** Paper and ink of the four avatars, by `Person.tint`. */
    val avatars: List<Pair<Color, Color>>,
)

private val light = Palette(
    frame = Color(0xFFF5F7FA),
    sheet = Color(0xFFFFFFFF),
    raised = Color(0xFFFFFFFF),
    field = Color(0xFFEDF1F6),
    line = Color(0xFFE2E7EE),
    ink = Color(0xFF19202A),
    mute = Color(0xFF57616E),
    selected = Color(0xFFE3ECF6),
    cta = Color(0xFF1F5FA6),
    ctaInk = Color(0xFFFFFFFF),
    ok = Color(0xFF2E5E4E),
    failed = Color(0xFFA8202A),
    scrim = Color(0x5219202A),
    avatars = listOf(
        Color(0xFFD3E5DC) to Color(0xFF2E5E4E),
        Color(0xFFF1D9DC) to Color(0xFF7A1F2B),
        Color(0xFFDFE6CF) to Color(0xFF4F552D),
        Color(0xFFD2E2F3) to Color(0xFF1B558F),
    ),
)
private val dark = Palette(
    frame = Color(0xFF0B0C0E),
    sheet = Color(0xFF131417),
    raised = Color(0xFF1A1C20),
    field = Color(0xFF1A1C20),
    line = Color(0xFF24262B),
    ink = Color(0xFFECECEE),
    mute = Color(0xFF9A9CA3),
    selected = Color(0xFF1A1E25),
    cta = Color(0xFF9CC3EE),
    ctaInk = Color(0xFF0B1726),
    ok = Color(0xFF6FB39A),
    failed = Color(0xFFF2A7A7),
    scrim = Color(0x8F000000),
    avatars = listOf(
        Color(0xFF1F3B31) to Color(0xFFA6D8C4),
        Color(0xFF46242C) to Color(0xFFEFB9C0),
        Color(0xFF323A20) to Color(0xFFD0D7A4),
        Color(0xFF203A57) to Color(0xFFB9D6F5),
    ),
)
private val LocalPalette = staticCompositionLocalOf { light }

/** The sizes of docs/DESIGN.md's phone scale, by Material's role names. */
private val type = Typography(
    headlineSmall = TextStyle(fontSize = 24.sp, lineHeight = 32.sp, fontWeight = FontWeight.Medium),
    titleLarge = TextStyle(fontSize = 22.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold),
    bodyLarge = TextStyle(fontSize = 16.sp, lineHeight = 22.sp),
    bodyMedium = TextStyle(fontSize = 14.sp, lineHeight = 20.sp),
    bodySmall = TextStyle(fontSize = 12.sp, lineHeight = 18.sp),
    labelLarge = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold),
)

/** Text of an email. */
val reading = TextStyle(fontSize = 16.sp, lineHeight = 26.sp)

object Merle {
    val colors: Palette
        @Composable get() = LocalPalette.current
}

@Composable
fun MerleTheme(content: @Composable () -> Unit) {
    val isDark = isSystemInDarkTheme()
    val palette = if (isDark) dark else light
    val scheme = (if (isDark) darkColorScheme() else lightColorScheme()).copy(
        primary = palette.cta,
        onPrimary = palette.ctaInk,
        background = palette.frame,
        onBackground = palette.ink,
        surface = palette.sheet,
        onSurface = palette.ink,
        onSurfaceVariant = palette.mute,
        surfaceContainer = palette.raised,
        surfaceContainerLow = palette.sheet,
        surfaceContainerHigh = palette.raised,
        surfaceTint = Color.Transparent,
        outline = palette.line,
        outlineVariant = palette.line,
        error = palette.failed,
        inverseSurface = palette.raised,
        inverseOnSurface = palette.ink,
        inversePrimary = palette.ink,
        scrim = palette.scrim,
    )
    CompositionLocalProvider(LocalPalette provides palette) {
        MaterialTheme(colorScheme = scheme, typography = type, content = content)
    }
}
