package email.merle.android.search

import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.hintText
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.BarButton
import email.merle.android.design.Mark
import email.merle.android.design.fieldColors

/** What to search for, where the list has its search, and the way back to the list. */
@Composable
fun SearchBar(typed: TextFieldState, onAction: (SearchAction) -> Unit) = Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
    Row(
        Modifier.statusBarsPadding().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal)).padding(start = 4.dp, end = 16.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val name = stringResource(R.string.search_mail)
        val focus = remember { FocusRequester() }
        val focused = LocalFocusManager.current
        // Once: not when the phone is turned, or on the way back from a message.
        var isBegun by rememberSaveable { mutableStateOf(false) }
        LaunchedEffect(Unit) {
            if (!isBegun) focus.requestFocus()
            isBegun = true
        }
        BarButton(R.drawable.ic_arrow_left, R.string.back) { onAction(SearchAction.Back) }
        OutlinedTextField(
            typed,
            Modifier.weight(1f).focusRequester(focus).semantics { hintText = name },
            placeholder = { Text(name, Modifier.clearAndSetSemantics {}, maxLines = 1) },
            leadingIcon = { Mark(R.drawable.ic_search, MaterialTheme.colorScheme.onSurfaceVariant) },
            trailingIcon = if (typed.text.isEmpty()) null else ({
                BarButton(R.drawable.ic_close, R.string.clear) {
                    onAction(SearchAction.Clear)
                    focus.requestFocus()
                }
            }),
            keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Search),
            onKeyboardAction = {
                onAction(SearchAction.Submit)
                focused.clearFocus()
            },
            lineLimits = TextFieldLineLimits.SingleLine,
            shape = CircleShape,
            colors = fieldColors(MaterialTheme.colorScheme.surfaceContainerHigh),
        )
    }
}
