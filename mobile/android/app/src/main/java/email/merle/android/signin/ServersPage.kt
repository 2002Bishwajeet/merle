package email.merle.android.signin

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.FailureLine
import email.merle.android.design.Mark
import email.merle.android.signin.SignInUiState.Field

/** Everything a sign-in is made of, for when it has to be typed or corrected. */
@Composable
fun ServersPage(state: SignInUiState, fields: SignInFields, onAction: (SignInAction) -> Unit) = SignInCard(
    step = 2,
    title = stringResource(R.string.servers_title),
    line = state.email,
    back = { onAction(SignInAction.Back) },
    canGoBack = state.canGoBack,
) {
    val signIn = { onAction(SignInAction.SignIn) }
    state.found?.warning?.let { Notice(it) }
    state.words(null)?.let { FailureLine(it, Modifier.padding(top = 16.dp)) }
    Column(Modifier.padding(top = 16.dp), Arrangement.spacedBy(16.dp)) {
        AppPasswordField(fields.password, state.words(Field.PASSWORD))
        ServerFields(fields, state::words, signIn)
    }
    SignInButton(state.isBusy, signIn, Modifier.padding(top = 24.dp))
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
