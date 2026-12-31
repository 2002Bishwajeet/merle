package email.merle.android.tabs

import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.error
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.shown
import email.merle.android.design.Chip
import email.merle.android.design.FailureLine
import email.merle.core.MailRule

/** The rules of one [kind], and another being [typed], which [add] keeps. */
@Composable
fun RuleField(title: String, kind: RuleKind, state: TabUiState, typed: TextFieldState, add: () -> Unit, remove: (MailRule) -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
    val colors = MaterialTheme.colorScheme
    var isFocused by remember { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    val refusal = state.refusals[kind]
    val spokenRefusal = refusal?.shown
    val label = stringResource(R.string.add_to, title)
    val frame = when {
        refusal != null -> colors.error
        isFocused -> colors.primary
        else -> null
    }
    val shape = MaterialTheme.shapes.medium
    Text(title, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleSmall)
    Surface({ focus.requestFocus() }, Modifier.fillMaxWidth().then(if (frame == null) Modifier else Modifier.border(2.dp, frame, shape)), shape = shape, color = colors.surfaceContainerHigh) {
        FlowRow(Modifier.padding(horizontal = 8.dp, vertical = 4.dp), Arrangement.spacedBy(6.dp), itemVerticalAlignment = Alignment.CenterVertically) {
            for (rule in state.settings?.rules.orEmpty()) if (rule.kind == kind) Chip(rule.words, state.people[rule], colors.surface) { remove(rule) }
            BasicTextField(
                typed,
                Modifier.weight(1f).widthIn(min = 96.dp).heightIn(min = 48.dp).padding(horizontal = 8.dp).focusRequester(focus).onFocusChanged {
                    if (isFocused && !it.isFocused) add()
                    isFocused = it.isFocused
                }.semantics {
                    contentDescription = label
                    if (spokenRefusal != null) error(spokenRefusal)
                },
                textStyle = MaterialTheme.typography.bodyLarge.copy(colors.onSurface),
                keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, if (kind == RuleKind.SUBJECT) KeyboardType.Text else KeyboardType.Email, ImeAction.Done),
                onKeyboardAction = { add() },
                lineLimits = TextFieldLineLimits.SingleLine,
                cursorBrush = SolidColor(colors.primary),
                decorator = {
                    Box(contentAlignment = Alignment.CenterStart) {
                        if (typed.text.isEmpty()) Text(stringResource(R.string.add), style = MaterialTheme.typography.bodyLarge, color = colors.onSurfaceVariant)
                        it()
                    }
                },
            )
        }
    }
    refusal?.let { FailureLine(it) }
}
