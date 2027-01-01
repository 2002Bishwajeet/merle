package email.merle.android.signin

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.KeyboardActionHandler
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.TextObfuscationMode
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextFieldLabelPosition
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.android.design.FailureLine
import email.merle.android.design.fieldColors

/** The password, which can be shown while it is typed. Without [submit] the keyboard goes on to the next field. */
@Composable
fun AppPasswordField(
    text: TextFieldState,
    failure: Words?,
    modifier: Modifier = Modifier,
    paper: Color = MaterialTheme.colorScheme.surfaceContainerHigh,
    prompt: String? = null,
    submit: (() -> Unit)? = null,
) {
    var isShown by remember { mutableStateOf(false) }
    OutlinedSecureTextField(
        text,
        modifier.fillMaxWidth().semantics { contentType = ContentType.Password },
        labelPosition = TextFieldLabelPosition.Above(),
        label = { FieldName(stringResource(R.string.app_password)) },
        placeholder = prompt?.let { { Text(it) } },
        trailingIcon = {
            IconButton({ isShown = !isShown }) {
                Icon(painterResource(if (isShown) R.drawable.ic_eye_off else R.drawable.ic_eye), stringResource(if (isShown) R.string.hide_password else R.string.show_password))
            }
        },
        supportingText = failure?.let { { FailureLine(it) } },
        isError = failure != null,
        textObfuscationMode = if (isShown) TextObfuscationMode.Visible else TextObfuscationMode.RevealLastTyped,
        keyboardOptions = KeyboardOptions(
            autoCorrectEnabled = false,
            keyboardType = KeyboardType.Password,
            imeAction = if (submit == null) ImeAction.Next else ImeAction.Go,
        ),
        onKeyboardAction = submit?.let { KeyboardActionHandler { _ -> it() } },
        shape = MaterialTheme.shapes.medium,
        colors = fieldColors(paper),
    )
}
