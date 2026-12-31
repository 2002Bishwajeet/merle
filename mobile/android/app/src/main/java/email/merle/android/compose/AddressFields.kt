package email.merle.android.compose

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.hintText
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Chip
import email.merle.android.design.isLargeText
import email.merle.core.Person

/** Who the message goes to. Cc and Bcc come when they are asked for or have someone in them. */
@Composable
fun AddressFields(
    people: Map<Recipients, List<Person>>,
    looksUp: Boolean,
    isEditable: Boolean,
    typed: Map<Recipients, TextFieldState>,
    focus: Map<Recipients, FocusRequester>,
    focused: Recipients?,
    onFocus: (Recipients?) -> Unit,
    goOn: () -> Unit,
    onAction: (ComposeAction) -> Unit,
) {
    val hasCopies = people[Recipients.Cc].orEmpty().isNotEmpty() || people[Recipients.Bcc].orEmpty().isNotEmpty()
    var showsCopies by rememberSaveable { mutableStateOf(hasCopies) }
    var asksForCopies by rememberSaveable { mutableStateOf(false) }
    val field = @Composable { recipients: Recipients, modifier: Modifier ->
        AddressField(recipients, people[recipients].orEmpty(), typed.getValue(recipients), isEditable, modifier.focusRequester(focus.getValue(recipients)), {
            if (it) onFocus(recipients) else if (focused == recipients) {
                onAction(ComposeAction.Leave(recipients))
                onFocus(null)
            }
        }, goOn, onAction)
    }
    val isLarge = isLargeText
    val askForCopies = @Composable {
        if (!showsCopies && focused == Recipients.To) {
            TextButton({
                showsCopies = true
                asksForCopies = true
            }, Modifier.offset(x = if (isLarge) (-12).dp else 0.dp)) { Text(stringResource(R.string.cc_bcc), color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            field(Recipients.To, Modifier)
            if (isLarge) askForCopies()
        }
        if (!isLarge) askForCopies()
    }
    if (showsCopies && !(looksUp && focused == Recipients.To)) {
        HorizontalDivider()
        field(Recipients.Cc, Modifier)
        LaunchedEffect(asksForCopies) {
            if (asksForCopies) focus.getValue(Recipients.Cc).requestFocus()
            asksForCopies = false
        }
        if (!(looksUp && focused == Recipients.Cc)) {
            HorizontalDivider()
            field(Recipients.Bcc, Modifier)
        }
    }
}

/** To, Cc or Bcc: the people in it, and what is being typed. */
@Composable
private fun AddressField(
    field: Recipients,
    people: List<Person>,
    typed: TextFieldState,
    isEditable: Boolean,
    modifier: Modifier,
    onFocus: (Boolean) -> Unit,
    goOn: () -> Unit,
    onAction: (ComposeAction) -> Unit,
) {
    val name = stringResource(field.label)
    Named(name) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), itemVerticalAlignment = Alignment.CenterVertically) {
            for (person in people) Chip(person.name, person, isEditable = isEditable) { onAction(ComposeAction.Remove(person, field)) }
            BasicTextField(
                typed,
                modifier.weight(1f).widthIn(min = 96.dp).heightIn(min = 48.dp).onFocusChanged { onFocus(it.isFocused) }.semantics {
                    hintText = name
                    contentType = ContentType.EmailAddress
                },
                readOnly = !isEditable,
                textStyle = MaterialTheme.typography.bodyLarge.copy(MaterialTheme.colorScheme.onSurface),
                keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, KeyboardType.Email, ImeAction.Next),
                onKeyboardAction = { if (typed.text.isEmpty()) goOn() else onAction(ComposeAction.Enter(field)) },
                lineLimits = TextFieldLineLimits.SingleLine,
                cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                decorator = { Row(verticalAlignment = Alignment.CenterVertically) { it() } },
            )
        }
    }
}

private val Recipients.label
    get() = when (this) {
        Recipients.To -> R.string.to
        Recipients.Cc -> R.string.cc
        Recipients.Bcc -> R.string.bcc
    }
