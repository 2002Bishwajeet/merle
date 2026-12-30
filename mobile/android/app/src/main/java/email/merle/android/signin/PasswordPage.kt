package email.merle.android.signin

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.fromHtml
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.FailureLine
import email.merle.android.design.MainButton
import email.merle.android.design.Mark
import email.merle.android.design.extendedColors
import email.merle.android.design.isLargeText
import email.merle.core.BrowserSignIn

@Composable
fun PasswordPage(state: SignInUiState, fields: SignInFields, onAction: (SignInAction) -> Unit) = SignInCard(
    step = 2,
    title = stringResource(R.string.sign_in_to, state.domain),
    line = state.email,
    back = { onAction(SignInAction.Back) },
    canGoBack = !state.isBusy,
    picture = R.drawable.art_sign_in,
) {
    FoundServersCard(fields, !state.isBusy) { onAction(SignInAction.ChangeServers) }
    AppPasswordField(fields.password, state.words(SignInUiState.Field.PASSWORD), Modifier.padding(top = 16.dp)) { onAction(SignInAction.SignIn) }
    val link = TextLinkStyles(SpanStyle(MaterialTheme.colorScheme.primary, textDecoration = TextDecoration.Underline))
    val isGoogle = state.found?.browser == BrowserSignIn.GOOGLE
    Text(
        AnnotatedString.fromHtml(stringResource(if (isGoogle) R.string.make_google_password else R.string.make_password), link),
        Modifier.padding(top = 8.dp),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    state.words(null)?.let { FailureLine(it, Modifier.padding(top = 16.dp)) }
    MainButton(
        stringResource(R.string.sign_in),
        { onAction(SignInAction.SignIn) },
        Modifier.padding(top = 16.dp),
        busy = if (state.isBusy) stringResource(R.string.signing_in) else null,
    )
}

/** Where the password goes, with a way to change it, which large text leaves no room for beside it. */
@Composable
private fun FoundServersCard(fields: SignInFields, canChange: Boolean, change: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val isLarge = isLargeText
    val button = @Composable { modifier: Modifier -> TextButton(change, ButtonDefaults.shapes(), modifier, enabled = canChange) { Text(stringResource(R.string.change)) } }
    Surface(Modifier.padding(top = 16.dp).fillMaxWidth(), MaterialTheme.shapes.medium, colors.surfaceContainerHigh, colors.onSurface) {
        Row(Modifier.padding(start = 14.dp, top = 12.dp, end = 4.dp, bottom = 12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Mark(R.drawable.ic_circle_check, MaterialTheme.extendedColors.ok, size = 20.dp)
            Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
                Text(stringResource(R.string.found_servers), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                Text(
                    "${fields.imapHost.text}, ${fields.imapPort.text}\n${fields.smtpHost.text}, ${fields.smtpPort.text}",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.onSurfaceVariant,
                )
                if (isLarge) button(Modifier.offset(x = (-16).dp))
            }
            if (!isLarge) button(Modifier)
        }
    }
}
