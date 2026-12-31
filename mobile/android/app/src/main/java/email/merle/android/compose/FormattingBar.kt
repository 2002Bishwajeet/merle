package email.merle.android.compose

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.android.design.BarButton
import email.merle.core.Look
import email.merle.core.linkAddress

/** Bold, italic, a list or a link for the chosen text, or for what is typed next. */
@Composable
fun FormattingBar(letter: Letter, isEnabled: Boolean, tell: (Words) -> Unit, close: () -> Unit) = Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween) {
    var asksAddress by rememberSaveable { mutableStateOf(false) }
    val looks = letter.looks
    Toggle(R.drawable.ic_bold, R.string.bold, Look.Bold in looks, isEnabled) { letter.toggle(Look.Bold) }
    Toggle(R.drawable.ic_italic, R.string.italic, Look.Italic in looks, isEnabled) { letter.toggle(Look.Italic) }
    Toggle(R.drawable.ic_list, R.string.bulleted_list, letter.isInList, isEnabled) { letter.toggleList() }
    Toggle(R.drawable.ic_link, R.string.link, letter.link != null, isEnabled) { asksAddress = true }
    BarButton(R.drawable.ic_close, R.string.close_formatting, onClick = close)
    if (asksAddress) LinkDialog(letter, tell) { asksAddress = false }
}

@Composable
private fun Toggle(@DrawableRes icon: Int, @StringRes label: Int, isOn: Boolean, isEnabled: Boolean, toggle: () -> Unit) = IconToggleButton(
    isOn,
    { toggle() },
    IconButtonDefaults.toggleableShapes(),
    enabled = isEnabled,
    colors = IconButtonDefaults.iconToggleButtonColors(
        checkedContainerColor = MaterialTheme.colorScheme.secondaryContainer,
        checkedContentColor = MaterialTheme.colorScheme.primary,
    ),
) { Icon(painterResource(icon), stringResource(label), Modifier.size(24.dp)) }

@Composable
private fun LinkDialog(letter: Letter, tell: (Words) -> Unit, close: () -> Unit) {
    val link = letter.link
    val address = rememberTextFieldState(link.orEmpty())
    AlertDialog(
        onDismissRequest = close,
        title = { Text(stringResource(R.string.link)) },
        text = {
            OutlinedTextField(
                address,
                label = { Text(stringResource(R.string.address)) },
                keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, KeyboardType.Uri),
                lineLimits = TextFieldLineLimits.SingleLine,
            )
        },
        confirmButton = {
            TextButton({
                val typed = address.text.toString()
                val whole = linkAddress(typed)
                if (whole != null) letter.link(whole, typed.trim()) else tell(Words.Own(R.string.not_an_address, Words.Said(typed)))
                close()
            }) { Text(stringResource(R.string.add)) }
        },
        dismissButton = {
            Row {
                if (link != null) {
                    TextButton({
                        letter.unlink()
                        close()
                    }) { Text(stringResource(R.string.remove_link)) }
                }
                TextButton(close) { Text(stringResource(R.string.cancel)) }
            }
        },
    )
}
