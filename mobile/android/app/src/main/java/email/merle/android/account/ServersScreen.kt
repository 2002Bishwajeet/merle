package email.merle.android.account

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.design.CardPage
import email.merle.android.design.FailureLine
import email.merle.android.design.MainButton
import email.merle.android.signin.AppPasswordField
import email.merle.android.signin.ServerFields
import email.merle.android.signin.SignInFields
import email.merle.android.signin.SignInUiState.Field

@Composable
fun ServersScreen(viewModel: ServersViewModel, name: String, close: () -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(state.isSaved) { if (state.isSaved) close() }
    // What the servers answer is waited for.
    BackHandler(state.isBusy) {}
    ServersContent(state, viewModel.fields, name, viewModel::save) { if (!state.isBusy) close() }
}

/** The sign-in's form with what the account called [name] has. */
@Composable
fun ServersContent(state: ServersUiState, fields: SignInFields, name: String, save: () -> Unit, close: () -> Unit) =
    CardPage(stringResource(R.string.servers_title), stringResource(R.string.back_to, name), close, state.account?.email) {
        Column(Modifier.padding(start = 24.dp, top = 8.dp, end = 24.dp), Arrangement.spacedBy(16.dp)) {
            state.words(null)?.let { FailureLine(it) }
            AppPasswordField(fields.password, state.words(Field.PASSWORD) ?: state.words(Field.EMAIL), prompt = stringResource(R.string.unchanged))
            ServerFields(fields, state::words, save)
            MainButton(
                stringResource(if (state.failure == null) R.string.save else R.string.try_again),
                save,
                Modifier.padding(top = 8.dp),
                busy = if (state.isBusy) stringResource(R.string.signing_in) else null,
            )
        }
    }
