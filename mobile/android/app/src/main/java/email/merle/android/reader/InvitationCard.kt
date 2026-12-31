package email.merle.android.reader

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ToggleButton
import androidx.compose.material3.ToggleButtonDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.android.design.isLargeText
import email.merle.core.AttachedFile
import email.merle.core.Invitation
import email.merle.core.InvitationAnswer

/** The meeting an email is about, and the answers to it while it can be answered. */
@Composable
fun InvitationCard(invitation: Invitation, isAnswering: Boolean, answer: (InvitationAnswer) -> Unit, openCalendar: (AttachedFile) -> Unit) = Surface(
    Modifier.padding(top = 12.dp).fillMaxWidth(),
    MaterialTheme.shapes.medium,
    MaterialTheme.colorScheme.surfaceContainerHigh,
    MaterialTheme.colorScheme.onSurface,
) {
    Column(Modifier.padding(16.dp), Arrangement.spacedBy(8.dp)) {
        Text(invitation.title, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium)
        invitation.starts?.let { starts ->
            val times = meetingTimes(LocalContext.current, starts, invitation.ends)
            Line(R.drawable.ic_calendar, listOfNotNull(times, invitation.repeats).joinToString("\n"), if (invitation.cancelled) TextDecoration.LineThrough else null)
        }
        invitation.place?.let { Line(R.drawable.ic_map_pin, it) }
        invitation.people?.let { Line(R.drawable.ic_users, it) }
        for (note in invitation.notes) Line(R.drawable.ic_triangle_alert, note)
        if (invitation.answers != null) {
            Answers(invitation.answer, isAnswering, answer)
            Text(
                invitation.answers.orEmpty(),
                Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        invitation.calendar?.let { file ->
            TextButton({ openCalendar(file) }, ButtonDefaults.shapes(), Modifier.offset(x = (-16).dp)) { Text(stringResource(R.string.open_in_calendar)) }
        }
    }
}

@Composable
private fun Line(@DrawableRes icon: Int, text: String, decoration: TextDecoration? = null) = Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
    Mark(icon, MaterialTheme.colorScheme.onSurfaceVariant, Modifier.padding(top = 2.dp), size = 18.dp)
    Text(text, style = MaterialTheme.typography.bodyMedium, textDecoration = decoration)
}

/** The three answers, the [given] one marked. */
@Composable
private fun Answers(given: InvitationAnswer?, isAnswering: Boolean, answer: (InvitationAnswer) -> Unit) {
    val buttons = @Composable { modifier: Modifier ->
        for (one in InvitationAnswer.entries) {
            ToggleButton(
                checked = one == given,
                onCheckedChange = { if (one != given && !isAnswering) answer(one) },
                modifier = modifier.heightIn(min = 48.dp).semantics { role = Role.RadioButton },
                colors = ToggleButtonDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainerHighest),
                contentPadding = PaddingValues(horizontal = 8.dp),
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (one == given) Mark(R.drawable.ic_check, MaterialTheme.colorScheme.onPrimary, size = 16.dp)
                    Text(stringResource(one.label), fontWeight = FontWeight.Medium)
                }
            }
        }
    }
    if (isLargeText) {
        Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(4.dp)) { buttons(Modifier.fillMaxWidth()) }
    } else {
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) { buttons(Modifier.weight(1f)) }
    }
}

@get:StringRes
private val InvitationAnswer.label: Int
    get() = when (this) {
        InvitationAnswer.ACCEPTED -> R.string.accept
        InvitationAnswer.MAYBE -> R.string.maybe
        InvitationAnswer.DECLINED -> R.string.decline
    }
