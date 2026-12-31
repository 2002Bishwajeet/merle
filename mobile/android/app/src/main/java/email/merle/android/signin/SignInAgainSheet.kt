package email.merle.android.signin

import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.BottomSheet
import email.merle.android.session.SessionUiState.SignInAgain

/** A new password for an account whose server refused the old one. */
@Composable
fun SignInAgainSheet(state: SignInAgain, email: String, isRefused: Boolean, password: TextFieldState, close: () -> Unit, signIn: () -> Unit) = BottomSheet(stringResource(if (isRefused) R.string.update_password else R.string.sign_in_again), close, state.isBusy) {
    val inset = Modifier.padding(horizontal = 8.dp)
    Text(email, inset, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    // A sheet is as dark as a field elsewhere.
    AppPasswordField(password, state.failure, inset.padding(top = 16.dp), MaterialTheme.colorScheme.surfaceContainerHighest, submit = signIn)
    SignInButton(state.isBusy, signIn, inset.padding(top = 16.dp))
}
