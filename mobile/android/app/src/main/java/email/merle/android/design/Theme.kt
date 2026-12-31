package email.merle.android.design

import android.content.Context
import android.content.res.Configuration
import android.view.ContextThemeWrapper
import androidx.compose.material3.MaterialExpressiveTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MotionScheme
import androidx.compose.material3.Typography
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.sp
import email.merle.android.R
import email.merle.android.data.usualLooks
import email.merle.core.Appearance
import email.merle.core.Density
import email.merle.core.Looks

private val LocalExtendedColors = staticCompositionLocalOf { lightExtended }

val MaterialTheme.extendedColors: ExtendedColors
    @Composable get() = LocalExtendedColors.current

/** The sizes of docs/DESIGN.md's phone scale, by Material's role names. */
private val typography = Typography(
    headlineLarge = TextStyle(fontSize = 32.sp, lineHeight = 40.sp, fontWeight = FontWeight.SemiBold),
    headlineMedium = TextStyle(fontSize = 28.sp, lineHeight = 34.sp, fontWeight = FontWeight.SemiBold),
    titleLarge = TextStyle(fontSize = 22.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold),
    titleMedium = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold),
    bodyLarge = TextStyle(fontSize = 16.sp, lineHeight = 22.sp),
    bodyMedium = TextStyle(fontSize = 14.sp, lineHeight = 20.sp),
    bodySmall = TextStyle(fontSize = 12.sp, lineHeight = 18.sp),
    labelLarge = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold),
)

/** Text of an email. */
val reading = TextStyle(fontSize = 16.sp, lineHeight = 26.sp)

/** Links in text. */
val linkStyle: SpanStyle
    @Composable get() = SpanStyle(MaterialTheme.colorScheme.primary, textDecoration = TextDecoration.Underline)

val linkStyles: TextLinkStyles
    @Composable get() = TextLinkStyles(linkStyle)

private val LocalIsCompact = staticCompositionLocalOf { false }

/** Whether a row of the list has one line, and no photo. */
val MaterialTheme.isCompact: Boolean
    @Composable get() = LocalIsCompact.current

/** The theme of [this] on a phone with this [configuration]: any but the system's. */
fun Appearance.themeIn(configuration: Configuration): Appearance = when {
    this != Appearance.SYSTEM -> this
    configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES -> Appearance.DARK
    else -> Appearance.LIGHT
}

val Appearance.isDark: Boolean get() = this == Appearance.DARK || this == Appearance.DUSK

/** Material 3 Expressive in the colours of [looks], never the wallpaper's. */
@Composable
fun MerleTheme(looks: Looks = usualLooks, content: @Composable () -> Unit) {
    val theme = looks.appearance.themeIn(LocalConfiguration.current)
    val context = contextOf(theme)
    CompositionLocalProvider(
        LocalContext provides context,
        LocalConfiguration provides context.resources.configuration,
        LocalExtendedColors provides if (theme.isDark) darkExtended else lightExtended,
        LocalIsCompact provides (looks.density == Density.COMPACT),
    ) {
        MaterialExpressiveTheme(remember(theme, looks.accent) { colorsOf(theme, looks.accent) }, MotionScheme.expressive(), typography = typography, content = content)
    }
}

/** Has the pictures be those of [theme] too, whatever the phone's own is. */
@Composable
private fun contextOf(theme: Appearance): Context {
    val (context, configuration) = LocalContext.current to LocalConfiguration.current
    return remember(context, configuration, theme.isDark) {
        val night = if (theme.isDark) Configuration.UI_MODE_NIGHT_YES else Configuration.UI_MODE_NIGHT_NO
        ContextThemeWrapper(context, R.style.Theme_Merle).apply {
            applyOverrideConfiguration(Configuration(configuration).apply { uiMode = uiMode and Configuration.UI_MODE_NIGHT_MASK.inv() or night })
        }
    }
}
