package email.merle.android.tabs

import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.android.design.BottomSheet
import email.merle.android.design.MainButton
import email.merle.android.signin.SignInField

/** Asks for a tab's name, and has [save] keep it. It stays open, and says why, when that is refused. */
@Composable
fun NameSheet(title: String, action: String, name: String, close: () -> Unit, save: suspend (String) -> Unit) {
    val text = rememberTextFieldState(name)
    var refusal by remember { mutableStateOf<Words?>(null) }
    var isSaving by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val finish = {
        if (!isSaving) {
            isSaving = true
            refusal = null
            scope.attempt({
                refusal = it.words
                isSaving = false
            }) {
                save(text.text.toString())
                close()
            }
        }
    }
    BottomSheet(title, close, isSaving) {
        val focus = remember { FocusRequester() }
        LaunchedEffect(Unit) { focus.requestFocus() }
        SignInField(
            stringResource(R.string.tab_name),
            text,
            Modifier.padding(horizontal = 8.dp).focusRequester(focus),
            failure = refusal,
            capitalization = KeyboardCapitalization.Sentences,
            submit = { finish() },
        )
        MainButton(action, { finish() }, Modifier.padding(start = 8.dp, top = 16.dp, end = 8.dp))
    }
}
