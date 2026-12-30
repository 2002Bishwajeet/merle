package email.merle.android.reader

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.android.design.color
import email.merle.android.design.icon
import email.merle.android.design.scaled
import email.merle.core.Protection
import email.merle.core.TrustTone

/** What protects an email, in a line, and the way to the rest of it. */
@Composable
fun TrustLine(protection: Protection, show: () -> Unit, review: () -> Unit) {
    val color = protection.tone.color
    Row(
        Modifier.padding(top = 4.dp).fillMaxWidth().clip(MaterialTheme.shapes.medium)
            .clickable(onClickLabel = stringResource(R.string.show_protection), role = Role.Button, onClick = show).heightIn(min = 48.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.width(40.dp.scaled), Alignment.Center) { Mark(protection.tone.icon, color, size = 20.dp) }
        Text(
            // A line never starts with the dot between two things.
            protection.line.replace(" ·", "\u00A0·"),
            Modifier.padding(start = 12.dp).weight(1f, fill = false),
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = if (protection.tone == TrustTone.FAILED) FontWeight.Medium else FontWeight.Normal,
            color = color,
        )
        if (!protection.reviewKey) Mark(R.drawable.ic_chevron_right, color, size = 16.dp, modifier = Modifier.padding(start = 4.dp))
    }
    if (protection.reviewKey) {
        FilledTonalButton(review, ButtonDefaults.shapes(), Modifier.padding(start = 40.dp.scaled + 12.dp)) { Text(stringResource(R.string.review_key)) }
    }
}
