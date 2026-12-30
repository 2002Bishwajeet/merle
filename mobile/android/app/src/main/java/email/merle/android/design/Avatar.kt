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
import androidx.compose.ui.unit.dp
import email.merle.core.Person

@Composable
fun Avatar(person: Person) {
    val colors = MaterialTheme.extendedColors.avatars
    val (paper, ink) = colors[person.tint.toInt() % colors.size]
    Box(Modifier.size(40.dp.scaled).background(paper, CircleShape).clearAndSetSemantics {}, Alignment.Center) {
        Text(person.initial, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, color = ink)
    }
}
