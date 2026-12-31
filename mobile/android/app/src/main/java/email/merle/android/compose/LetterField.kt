package email.merle.android.compose

import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.hintText
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.linkStyle
import email.merle.android.design.reading

/** The text of the message, as long as it gets: the sheet scrolls, not the field. */
@Composable
fun LetterField(letter: Letter, focus: FocusRequester, isEditable: Boolean) {
    val name = stringResource(R.string.message)
    val link = linkStyle
    BasicTextField(
        letter.text,
        Modifier.fillMaxWidth().padding(vertical = 12.dp).heightIn(min = 48.dp).focusRequester(focus).semantics { hintText = name },
        readOnly = !isEditable,
        inputTransformation = letter.input,
        textStyle = reading.copy(MaterialTheme.colorScheme.onSurface),
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
        cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
        outputTransformation = remember(letter, link) { letter.output(link) },
    )
}

@Composable
fun SubjectField(subject: TextFieldState, focus: FocusRequester, isEditable: Boolean, goOn: () -> Unit) {
    val name = stringResource(R.string.subject)
    Named(name) {
        BasicTextField(
            subject,
            Modifier.fillMaxWidth().heightIn(min = 48.dp).focusRequester(focus).semantics { hintText = name },
            readOnly = !isEditable,
            textStyle = MaterialTheme.typography.bodyLarge.copy(MaterialTheme.colorScheme.onSurface),
            keyboardOptions = KeyboardOptions(KeyboardCapitalization.Sentences, imeAction = ImeAction.Next),
            onKeyboardAction = { goOn() },
            lineLimits = TextFieldLineLimits.SingleLine,
            cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
            decorator = { Row(verticalAlignment = Alignment.CenterVertically) { it() } },
        )
    }
}
