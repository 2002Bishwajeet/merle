package email.merle.android

import android.graphics.BitmapFactory
import android.text.format.DateUtils
import androidx.annotation.DrawableRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import email.merle.core.Person
import email.merle.core.TrustTone
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

/** Text so large that a line holds one thing. */
val isLargeText: Boolean
    @Composable get() = LocalDensity.current.fontScale >= 1.5f

/** [this] at the size of the text beside it. */
val Dp.scaled: Dp
    @Composable get() = this * LocalDensity.current.fontScale.coerceIn(1f, 1.6f)

/** An icon beside a word that says the same, so TalkBack skips it. */
@Composable
fun Mark(@DrawableRes icon: Int, color: Color, size: Dp = 22.dp, modifier: Modifier = Modifier) =
    Icon(painterResource(icon), null, modifier.size(size.scaled), color)

@Composable
fun MarkButton(@DrawableRes icon: Int, label: String, modifier: Modifier = Modifier, color: Color = Merle.colors.ink, onClick: () -> Unit) =
    IconButton(onClick, modifier.size(48.dp)) { Icon(painterResource(icon), label, Modifier.size(22.dp), color) }

@Composable
fun Avatar(person: Person, size: Dp = 40.dp, modifier: Modifier = Modifier) {
    val colors = Merle.colors.avatars
    val (paper, ink) = colors[person.tint.toInt() % colors.size]
    Box(modifier.size(size.scaled).background(paper, CircleShape).clearAndSetSemantics {}, Alignment.Center) {
        Text(person.initial, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, color = ink)
    }
}

/** A button with an edge and no fill of its own. The one filled button of a screen is Material's. */
@Composable
fun EdgeButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    shape: Shape = RoundedCornerShape(12.dp),
    height: Dp = 48.dp,
    padding: PaddingValues = PaddingValues(horizontal = 14.dp),
    content: @Composable RowScope.() -> Unit,
) = OutlinedButton(
    onClick,
    modifier.heightIn(min = height),
    shape = shape,
    colors = ButtonDefaults.outlinedButtonColors(containerColor = Merle.colors.sheet, contentColor = Merle.colors.ink),
    border = BorderStroke(1.dp, Merle.colors.line),
    contentPadding = padding,
    content = content,
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BottomSheet(title: String, onClose: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded)),
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = Merle.colors.sheet,
        contentColor = Merle.colors.ink,
        scrimColor = Merle.colors.scrim,
        dragHandle = {
            Box(Modifier.padding(vertical = 8.dp).size(36.dp, 4.dp).background(Merle.colors.mute.copy(alpha = 0.5f), CircleShape))
        },
    ) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(start = 24.dp, end = 24.dp, bottom = 16.dp)) {
            Row(Modifier.padding(bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(title, Modifier.weight(1f).semantics { heading() }, style = MaterialTheme.typography.titleLarge)
                MarkButton(R.drawable.ic_close, stringResource(R.string.close), Modifier.offset(x = 13.dp), onClick = onClose)
            }
            content()
        }
    }
}

val TrustTone.color: Color
    @Composable get() = when (this) {
        TrustTone.GOOD -> Merle.colors.ok
        TrustTone.UNCHECKED -> Merle.colors.mute
        TrustTone.FAILED -> Merle.colors.failed
    }

val TrustTone.icon: Int
    get() = when (this) {
        TrustTone.GOOD -> R.drawable.ic_badge_check
        TrustTone.UNCHECKED -> R.drawable.ic_triangle_alert
        TrustTone.FAILED -> R.drawable.ic_shield_alert
    }

/**
 * One of Meryon's etchings (crates/app/assets/quiet), printed in the accent: the file is a mask, bright where the
 * ink is, so its brightness becomes the ink's opacity.
 */
@Composable
fun Etching(name: String, modifier: Modifier = Modifier) {
    val assets = LocalContext.current.assets
    val mask = remember(name) { assets.open("$name.webp").use(BitmapFactory::decodeStream).asImageBitmap() }
    val ink = Merle.colors.cta
    val print = ColorMatrix(
        floatArrayOf(
            0f, 0f, 0f, 0f, ink.red * 255,
            0f, 0f, 0f, 0f, ink.green * 255,
            0f, 0f, 0f, 0f, ink.blue * 255,
            1f, 0f, 0f, 0f, 0f,
        ),
    )
    Image(mask, null, modifier, contentScale = ContentScale.Fit, alignment = Alignment.BottomEnd, colorFilter = ColorFilter.colorMatrix(print))
}

/** The waves on a key's card, as in the desktop's key-waves.svg. */
@Composable
fun Waves(modifier: Modifier = Modifier) {
    val ink = Merle.colors.cta
    val fade = Brush.horizontalGradient(0f to Color.Transparent, 0.7f to Color.Black)
    Canvas(
        modifier.fillMaxWidth().height(52.dp)
            .graphicsLayer(alpha = 0.5f, compositingStrategy = CompositingStrategy.Offscreen)
            .drawWithContent {
                drawContent()
                drawRect(fade, blendMode = BlendMode.DstIn)
            },
    ) {
        repeat(3) { line ->
            val y = (10 + 16 * line).dp.toPx()
            val half = 27.dp.toPx()
            var at = Offset(if (line == 1) -half else 0f, y)
            var rise = -9.dp.toPx()
            val wave = Path().apply { moveTo(at.x, at.y) }
            while (at.x < size.width) {
                wave.quadraticTo(at.x + half / 2, y + rise, at.x + half, y)
                at = Offset(at.x + half, y)
                rise = -rise
            }
            drawPath(wave, ink, style = Stroke(1.25.dp.toPx()))
        }
    }
}

// Dates, in the phone's own language and clock.

/** "Today", "Yesterday", "Tuesday 8 December", and with the year outside this one. */
@Composable
fun dayHeading(day: LocalDate): String = when (day) {
    LocalDate.now() -> stringResource(R.string.today)
    LocalDate.now().minusDays(1) -> stringResource(R.string.yesterday)
    else -> formatted(day.atTime(12, 0).atZone(ZoneId.systemDefault()).toInstant(), DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_SHOW_DATE)
}

/** "08:49". */
@Composable
fun timeOf(date: Instant): String = formatted(date, DateUtils.FORMAT_SHOW_TIME)

/** "Today", "Yesterday", "19 Dec". */
@Composable
fun shortDay(date: Instant): String {
    val day = date.atZone(ZoneId.systemDefault()).toLocalDate()
    return if (day >= LocalDate.now().minusDays(1)) dayHeading(day) else formatted(date, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_MONTH)
}

/** "3 December". */
@Composable
fun longDay(date: Instant): String = formatted(date, DateUtils.FORMAT_SHOW_DATE)

@Composable
private fun formatted(date: Instant, flags: Int): String = DateUtils.formatDateTime(LocalContext.current, date.toEpochMilli(), flags)
