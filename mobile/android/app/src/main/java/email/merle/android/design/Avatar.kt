package email.merle.android.design

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import email.merle.core.Person

/** [person] as the [photo] of an account of this phone, or else as an initial. */
@Composable
fun Avatar(person: Person, size: Dp = 40.dp, photo: ImageBitmap? = null) {
    val colors = MaterialTheme.extendedColors.avatars
    val (paper, ink) = colors[person.tint.toInt() % colors.size]
    if (photo != null) return Image(photo, null, Modifier.size(size.scaled).clip(CircleShape), contentScale = ContentScale.Crop)
    Box(Modifier.size(size.scaled).background(paper, CircleShape).clearAndSetSemantics {}, Alignment.Center) {
        val style = if (size < 40.dp) MaterialTheme.typography.bodySmall else if (size > 40.dp) MaterialTheme.typography.headlineMedium else MaterialTheme.typography.bodyMedium
        Text(person.initial, style = style, fontWeight = FontWeight.SemiBold, color = ink)
    }
}
