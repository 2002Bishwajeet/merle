package email.merle.android.signin

import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.FailureLine
import email.merle.android.design.MainButton

@Composable
fun AddressPage(state: SignInUiState, fields: SignInFields, onAction: (SignInAction) -> Unit) {
    var isFocused by remember { mutableStateOf(false) }
    val height by animateDpAsState(if (isFocused) 112.dp else 208.dp, MaterialTheme.motionScheme.defaultSpatialSpec())
    val lookUp = { onAction(SignInAction.LookUp) }
    SignInCard(
        step = 1,
        title = stringResource(R.string.address_title),
        line = stringResource(R.string.address_line),
        back = { onAction(SignInAction.Back) },
        canGoBack = state.canGoBack,
        picture = R.drawable.art_address,
        pictureHeight = height,
    ) {
        SignInField(
            stringResource(R.string.email_address),
            fields.address,
            Modifier.padding(top = 20.dp).onFocusChanged { isFocused = it.hasFocus },
            showsLabel = false,
            prompt = "you@example.org",
            failure = state.words(SignInUiState.Field.EMAIL),
            keyboard = KeyboardType.Email,
            content = ContentType.EmailAddress,
            submit = lookUp,
        )
        state.words(null)?.let { FailureLine(it, Modifier.padding(top = 8.dp)) }
        MainButton(
            stringResource(R.string.continue_on),
            lookUp,
            Modifier.padding(top = 16.dp),
            busy = if (state.isBusy) stringResource(R.string.looking_up) else null,
        )
        Text(
            stringResource(R.string.app_password_note),
            Modifier.padding(top = 16.dp),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}
