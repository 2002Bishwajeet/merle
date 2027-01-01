package email.merle.android.design

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R

/** Something that is one of [choices], which a tap opens. */
@Composable
fun <T> ChoiceRow(title: String, choices: List<T>, chosen: T, name: @Composable (T) -> String, note: String? = null, start: (@Composable () -> Unit)? = null, choose: (T) -> Unit) {
    var isOpen by remember { mutableStateOf(false) }
    PageRow(title, Modifier.clickable(role = Role.DropdownList) { isOpen = true }, note, name(chosen), start = start, end = {
        Box {
            Mark(R.drawable.ic_chevron_down, MaterialTheme.colorScheme.onSurfaceVariant, size = 18.dp)
            DropdownMenu(isOpen, { isOpen = false }, shape = MaterialTheme.shapes.medium, containerColor = MaterialTheme.colorScheme.surfaceContainerHigh) {
                for (choice in choices) {
                    val isChosen = choice == chosen
                    DropdownMenuItem(
                        { Text(name(choice)) },
                        {
                            isOpen = false
                            choose(choice)
                        },
                        Modifier.semantics { selected = isChosen },
                        trailingIcon = if (isChosen) ({ Mark(R.drawable.ic_check, MaterialTheme.colorScheme.primary, size = 18.dp) }) else null,
                    )
                }
            }
        }
    })
}
