package email.merle.android.design

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.ToggleButton
import androidx.compose.material3.ToggleButtonDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/** One of [all] is chosen, with buttons that change shape as they are. */
@Composable
fun <T> Choices(all: List<T>, selected: T?, name: @Composable (T) -> String, choose: (T) -> Unit) = Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).selectableGroup().padding(horizontal = 16.dp, vertical = 4.dp),
        Arrangement.spacedBy(8.dp),
    ) {
        for (one in all) {
            ToggleButton(
                one == selected,
                { if (one != selected) choose(one) },
                Modifier.semantics { role = Role.RadioButton },
                colors = ToggleButtonDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
            ) { Text(name(one)) }
        }
    }
}
