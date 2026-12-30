package email.merle.android.design

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import email.merle.core.Person

@Composable
fun Avatar(person: Person, size: Dp = 40.dp) {
    val colors = MaterialTheme.extendedColors.avatars
    val (paper, ink) = colors[person.tint.toInt() % colors.size]
    Box(Modifier.size(size.scaled).background(paper, CircleShape).clearAndSetSemantics {}, Alignment.Center) {
        Text(person.initial, style = if (size < 40.dp) MaterialTheme.typography.bodySmall else MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, color = ink)
    }
}
