package email.merle.android.signin

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.android.design.isLargeText
import email.merle.android.signin.SignInUiState.Field

/** The two servers and the name to sign in with. [words] says what is wrong with a field. */
@Composable
fun ServerFields(fields: SignInFields, words: (Field) -> Words?, submit: () -> Unit) {
    Server(R.string.incoming, "imap.example.org", fields.imapHost, fields.imapPort, words, Field.IMAP_HOST, Field.IMAP_PORT)
    Server(R.string.outgoing, "smtp.example.org", fields.smtpHost, fields.smtpPort, words, Field.SMTP_HOST, Field.SMTP_PORT)
    SignInField(
        stringResource(R.string.username),
        fields.username,
        prompt = stringResource(R.string.same_as_address),
        content = ContentType.Username,
        submit = submit,
    )
}

/** A server and its port, which goes below it where large text leaves no room beside it. */
@Composable
private fun Server(@StringRes label: Int, prompt: String, host: TextFieldState, port: TextFieldState, words: (Field) -> Words?, hostField: Field, portField: Field) {
    val hostBox = @Composable { modifier: Modifier ->
        SignInField(stringResource(label), host, modifier, prompt = prompt, failure = words(hostField), keyboard = KeyboardType.Uri)
    }
    val portBox = @Composable { modifier: Modifier ->
        SignInField(stringResource(R.string.port), port, modifier, failure = words(portField), keyboard = KeyboardType.Number)
    }
    if (isLargeText) {
        Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
            hostBox(Modifier)
            portBox(Modifier)
        }
    } else {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            hostBox(Modifier.weight(1f))
            portBox(Modifier.width(96.dp))
        }
    }
}
