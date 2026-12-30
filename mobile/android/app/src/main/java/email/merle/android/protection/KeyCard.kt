package email.merle.android.protection

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.android.design.Waves
import email.merle.android.design.extendedColors
import email.merle.android.design.isLargeText
import email.merle.android.design.longDay
import email.merle.core.KeyState
import email.merle.core.SenderKey

/** A key to read out loud: whose it is, whether it was checked, and its fingerprint. */
@Composable
fun KeyCard(key: SenderKey, hasWaves: Boolean, modifier: Modifier = Modifier) =
    Surface(modifier.fillMaxWidth(), MaterialTheme.shapes.extraLarge, MaterialTheme.colorScheme.secondaryContainer) {
        Box {
            val isLarge = isLargeText
            if (hasWaves) Waves(Modifier.align(Alignment.BottomCenter).padding(bottom = 8.dp))
            Column(Modifier.padding(start = 20.dp, top = 16.dp, end = 20.dp, bottom = if (hasWaves) 68.dp else 20.dp)) {
                val checked = key.checkedAt
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(key.name, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold)
                    if (!isLarge) KeyStateLabel(key.state)
                }
                if (isLarge) KeyStateLabel(key.state)
                Text(
                    if (key.state == KeyState.CHECKED && checked != null) stringResource(R.string.checked_on, longDay(checked)) else key.email,
                    style = MaterialTheme.typography.bodyMedium,
                )
                val spoken = key.groups.joinToString(", ") { it.toList().joinToString(" ") }
                SelectionContainer(Modifier.padding(top = 12.dp)) {
                    Text(
                        // Five groups to a line, or two of them in the largest text.
                        key.groups.chunked(if (isLarge) 2 else 5).joinToString("\n") { it.joinToString(" ") },
                        Modifier.semantics { contentDescription = spoken },
                        fontFamily = FontFamily.Monospace,
                        fontSize = 16.sp,
                        lineHeight = 26.sp,
                        softWrap = false,
                    )
                }
            }
        }
    }

@Composable
private fun KeyStateLabel(state: KeyState) {
    val (icon, word, color) = when (state) {
        KeyState.CHECKED -> Triple(R.drawable.ic_circle_check, R.string.key_checked, MaterialTheme.extendedColors.ok)
        KeyState.NOT_CHECKED -> Triple(R.drawable.ic_triangle_alert, R.string.key_not_checked, LocalContentColor.current)
        KeyState.REJECTED -> Triple(R.drawable.ic_shield_alert, R.string.key_not_used, MaterialTheme.colorScheme.error)
    }
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
        Mark(icon, color, size = 16.dp)
        Text(stringResource(word), style = MaterialTheme.typography.bodyMedium, color = color)
    }
}
