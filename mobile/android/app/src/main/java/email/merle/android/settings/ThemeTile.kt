package email.merle.android.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.GenericShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import email.merle.android.design.colorsOf
import email.merle.core.Accent
import email.merle.core.Appearance

/** A look in its own colours: a page with a few lines and a button. That of the system is half light, half dark. */
@Composable
fun ThemeTile(appearance: Appearance, accent: Accent, isChosen: Boolean, modifier: Modifier, choose: () -> Unit) {
    val shape = RoundedCornerShape(12.dp)
    val colors = MaterialTheme.colorScheme
    Column(modifier.clip(shape).selectable(isChosen, role = Role.RadioButton, onClick = choose), Arrangement.spacedBy(8.dp)) {
        Box(Modifier.fillMaxWidth().height(76.dp).clip(shape)) {
            Page(if (appearance == Appearance.SYSTEM) Appearance.LIGHT else appearance, accent)
            if (appearance == Appearance.SYSTEM) Box(Modifier.clip(half)) { Page(Appearance.DARK, accent) }
            Box(Modifier.fillMaxSize().border(if (isChosen) 2.dp else 1.dp, if (isChosen) colors.primary else colors.outlineVariant, shape))
        }
        Text(stringResource(appearance.title), Modifier.padding(start = 4.dp, bottom = 4.dp), style = MaterialTheme.typography.bodyMedium, fontWeight = if (isChosen) FontWeight.SemiBold else null)
    }
}

/** The end of a tile, cut at a slant. */
private val half = GenericShape { size, direction ->
    val across = { part: Float -> if (direction == LayoutDirection.Ltr) size.width * part else size.width * (1 - part) }
    moveTo(across(0.58f), 0f)
    lineTo(across(1f), 0f)
    lineTo(across(1f), size.height)
    lineTo(across(0.42f), size.height)
}

@Composable
private fun Page(theme: Appearance, accent: Accent) {
    val colors = colorsOf(theme, accent)
    Column(
        Modifier.fillMaxSize().background(colors.surfaceContainer).padding(start = 14.dp, top = 14.dp, end = 14.dp).background(colors.surface, RoundedCornerShape(topStart = 8.dp, topEnd = 8.dp)).padding(12.dp),
        Arrangement.spacedBy(7.dp),
    ) {
        Box(Modifier.size(60.dp, 5.dp).background(colors.onSurface.copy(alpha = 0.85f), CircleShape))
        Box(Modifier.size(96.dp, 5.dp).background(colors.onSurface.copy(alpha = 0.35f), CircleShape))
        Box(Modifier.size(28.dp, 9.dp).background(colors.primary, RoundedCornerShape(4.dp)))
    }
}
