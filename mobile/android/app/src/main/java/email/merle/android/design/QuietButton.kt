package email.merle.android.design

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/** Something else to try, which isn't what the screen is for. [busy] says what it is doing, while that takes time. */
@Composable
fun QuietButton(text: String, modifier: Modifier = Modifier, @DrawableRes icon: Int? = null, busy: String? = null, onClick: () -> Unit) = OutlinedButton(
    { if (busy == null) onClick() },
    ButtonDefaults.shapes(),
    modifier.heightIn(min = 48.dp).semantics { liveRegion = LiveRegionMode.Polite },
    colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.onSurface),
) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        when {
            busy != null -> CircularProgressIndicator(Modifier.size(18.dp).clearAndSetSemantics {}, LocalContentColor.current, strokeWidth = 2.dp)
            icon != null -> Mark(icon, MaterialTheme.colorScheme.onSurface, size = 18.dp)
        }
        Text(busy ?: text)
    }
}
