package email.merle.android.design

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialExpressiveTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MotionScheme
import androidx.compose.material3.Typography
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.sp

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

/** Material 3 Expressive in Merle's own colours, never the wallpaper's. */
@Composable
fun MerleTheme(content: @Composable () -> Unit) {
    val isDark = isSystemInDarkTheme()
    CompositionLocalProvider(LocalExtendedColors provides if (isDark) darkExtended else lightExtended) {
        MaterialExpressiveTheme(if (isDark) darkColors else lightColors, MotionScheme.expressive(), typography = typography, content = content)
    }
}
