package email.merle.android.signin

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import email.merle.android.R
import email.merle.android.design.MainButton

@Composable
fun SignInButton(isBusy: Boolean, signIn: () -> Unit, modifier: Modifier) =
    MainButton(stringResource(R.string.sign_in), signIn, modifier, busy = if (isBusy) stringResource(R.string.signing_in) else null)
