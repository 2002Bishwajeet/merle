package email.merle.android.design

import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.Switch
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role

/** Something that is on or off. */
@Composable
fun ToggleRow(title: String, isOn: Boolean, note: String? = null, isEnabled: Boolean = true, start: (@Composable () -> Unit)? = null, turn: (Boolean) -> Unit) =
    PageRow(title, Modifier.toggleable(isOn, isEnabled, Role.Switch, onValueChange = turn), note, start = start, end = { Switch(isOn, null, enabled = isEnabled) })
