package email.merle.android.signin

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.unit.dp
import email.merle.android.R

private const val STEPS = 3

/** How far along signing in is. */
@Composable
fun StepMark(step: Int, modifier: Modifier = Modifier) {
    val spoken = stringResource(R.string.step_of, step, STEPS)
    Row(modifier.clearAndSetSemantics { contentDescription = spoken }, Arrangement.spacedBy(4.dp)) {
        for (mark in 1..STEPS) {
            val color = if (mark <= step) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant
            Box(Modifier.size(24.dp, 4.dp).background(color, CircleShape))
        }
    }
}
