package email.merle.android.signin

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.KeyboardActionHandler
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextFieldColors
import androidx.compose.material3.TextFieldLabelPosition
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import email.merle.android.data.Words
import email.merle.android.design.FailureLine

/** A field with its name above it and what is wrong with it below. */
@Composable
fun SignInField(
    label: String,
    text: TextFieldState,
    modifier: Modifier = Modifier,
    showsLabel: Boolean = true,
    prompt: String = "",
    failure: Words? = null,
    keyboard: KeyboardType = KeyboardType.Text,
    content: ContentType? = null,
    submit: (() -> Unit)? = null,
) = OutlinedTextField(
    text,
    modifier.fillMaxWidth().semantics {
        if (!showsLabel) contentDescription = label
        if (content != null) contentType = content
    },
    labelPosition = TextFieldLabelPosition.Above(),
    label = if (showsLabel) ({ FieldName(label) }) else null,
    placeholder = { Text(prompt) },
    supportingText = failure?.let { { FailureLine(it) } },
    isError = failure != null,
    keyboardOptions = KeyboardOptions(
        capitalization = KeyboardCapitalization.None,
        autoCorrectEnabled = false,
        keyboardType = keyboard,
        imeAction = if (submit == null) ImeAction.Next else ImeAction.Go,
    ),
    onKeyboardAction = submit?.let { KeyboardActionHandler { _ -> it() } },
    lineLimits = TextFieldLineLimits.SingleLine,
    shape = MaterialTheme.shapes.medium,
    colors = fieldColors(MaterialTheme.colorScheme.surfaceContainerHigh),
)

/** The name above a field. */
@Composable
fun FieldName(name: String) = Text(name, Modifier.padding(bottom = 4.dp), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)

/** Fields are filled, and have a border only while they are typed in or wrong. */
@Composable
fun fieldColors(paper: Color): TextFieldColors {
    val ink = MaterialTheme.colorScheme.onSurface
    return OutlinedTextFieldDefaults.colors(
        focusedContainerColor = paper,
        unfocusedContainerColor = paper,
        errorContainerColor = paper,
        unfocusedBorderColor = Color.Transparent,
        focusedLabelColor = ink,
        unfocusedLabelColor = ink,
        errorLabelColor = ink,
    )
}
