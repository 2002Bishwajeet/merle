package email.merle.android.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import email.merle.android.design.colorsOf
import email.merle.core.Accent
import email.merle.core.Appearance

/** An accent as it is in [theme], with its name and, once chosen, a ring around it. */
@Composable
fun AccentButton(accent: Accent, theme: Appearance, isChosen: Boolean, choose: () -> Unit) = Row(
    Modifier.clip(CircleShape).selectable(isChosen, role = Role.RadioButton, onClick = choose).heightIn(min = 48.dp).padding(horizontal = 8.dp),
    Arrangement.spacedBy(6.dp),
    Alignment.CenterVertically,
) {
    val color = colorsOf(theme, accent).primary
    Box(Modifier.size(32.dp).border(2.dp, if (isChosen) color else Color.Transparent, CircleShape).padding(4.dp).background(color, CircleShape))
    Text(stringResource(accent.title), style = MaterialTheme.typography.bodyMedium, fontWeight = if (isChosen) FontWeight.SemiBold else null)
}
