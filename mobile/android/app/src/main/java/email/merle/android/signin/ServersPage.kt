package email.merle.android.signin

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.FailureLine
import email.merle.android.design.MainButton
import email.merle.android.design.Mark
import email.merle.android.design.isLargeText
import email.merle.android.signin.SignInUiState.Field

/** Everything a sign-in is made of, for when it has to be typed or corrected. */
@Composable
fun ServersPage(state: SignInUiState, fields: SignInFields, onAction: (SignInAction) -> Unit) = SignInCard(
    step = 2,
    title = stringResource(R.string.servers_title),
    line = state.email,
    back = { onAction(SignInAction.Back) },
    canGoBack = !state.isBusy,
) {
    val signIn = { onAction(SignInAction.SignIn) }
    val notice = if (state.found == null) stringResource(R.string.no_servers_found, state.domain) else state.found.warning
    notice?.let { Notice(it) }
    state.words(null)?.let { FailureLine(it, Modifier.padding(top = 16.dp)) }
    Column(Modifier.padding(top = 16.dp), Arrangement.spacedBy(16.dp)) {
        AppPasswordField(fields.password, state.words(Field.PASSWORD))
        Server(R.string.incoming, "imap.example.org", fields.imapHost, fields.imapPort, state, Field.IMAP_HOST, Field.IMAP_PORT)
        Server(R.string.outgoing, "smtp.example.org", fields.smtpHost, fields.smtpPort, state, Field.SMTP_HOST, Field.SMTP_PORT)
        SignInField(
            stringResource(R.string.username),
            fields.username,
            prompt = stringResource(R.string.same_as_address),
            content = ContentType.Username,
            submit = signIn,
        )
    }
    MainButton(
        stringResource(R.string.sign_in),
        signIn,
        Modifier.padding(top = 24.dp),
        busy = if (state.isBusy) stringResource(R.string.signing_in) else null,
    )
}

/** A server and its port, which goes below it where large text leaves no room beside it. */
@Composable
private fun Server(@StringRes label: Int, prompt: String, host: TextFieldState, port: TextFieldState, state: SignInUiState, hostField: Field, portField: Field) {
    val hostBox = @Composable { modifier: Modifier ->
        SignInField(stringResource(label), host, modifier, prompt = prompt, failure = state.words(hostField), keyboard = KeyboardType.Uri)
    }
    val portBox = @Composable { modifier: Modifier ->
        SignInField(stringResource(R.string.port), port, modifier, failure = state.words(portField), keyboard = KeyboardType.Number)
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

@Composable
private fun Notice(words: String) = Surface(
    Modifier.padding(top = 16.dp).fillMaxWidth(),
    MaterialTheme.shapes.medium,
    MaterialTheme.colorScheme.surfaceContainerHigh,
    MaterialTheme.colorScheme.onSurface,
) {
    Row(Modifier.padding(14.dp), Arrangement.spacedBy(12.dp)) {
        Mark(R.drawable.ic_triangle_alert, MaterialTheme.colorScheme.onSurface, size = 18.dp)
        Text(words, style = MaterialTheme.typography.bodyMedium)
    }
}
