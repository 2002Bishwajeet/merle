package email.merle.android.compose

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.android.design.isToday
import email.merle.android.design.longDay
import email.merle.android.design.timeOf
import email.merle.core.Answered

/** The email that is answered, folded below the answer. */
@Composable
fun AnsweredEmail(answered: Answered) = Column(Modifier.padding(top = 12.dp)) {
    var isOpen by rememberSaveable { mutableStateOf(false) }
    val turn by animateFloatAsState(if (isOpen) 90f else 0f, MaterialTheme.motionScheme.fastSpatialSpec())
    val folded = stringResource(if (isOpen) R.string.open else R.string.folded)
    Row(
        Modifier.fillMaxWidth().clickable(role = Role.Button) { isOpen = !isOpen }.semantics { stateDescription = folded }.heightIn(min = 48.dp),
        Arrangement.spacedBy(10.dp),
        Alignment.CenterVertically,
    ) {
        val color = MaterialTheme.colorScheme.onSurfaceVariant
        Mark(R.drawable.ic_chevron_right, color, Modifier.graphicsLayer { rotationZ = turn }, 18.dp)
        Text(answered.title, style = MaterialTheme.typography.bodyMedium, color = color)
    }
    AnimatedVisibility(isOpen) {
        SelectionContainer { Text(answered.quoted, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant) }
    }
}

private val Answered.title: String
    @Composable get() {
        val date = date
        return when {
            date == null -> stringResource(R.string.wrote, sender.name)
            date.isToday -> stringResource(R.string.wrote_today, sender.name, timeOf(date))
            else -> stringResource(R.string.wrote_on, sender.name, longDay(date), timeOf(date))
        }
    }
