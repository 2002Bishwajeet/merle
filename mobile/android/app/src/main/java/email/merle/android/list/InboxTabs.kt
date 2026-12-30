package email.merle.android.list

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
import email.merle.core.InboxTab

/** The Inbox's tabs, as buttons that change shape when they are chosen. */
@Composable
fun InboxTabs(tabs: List<InboxTab>, selected: InboxTab?, choose: (InboxTab) -> Unit) = Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).selectableGroup().padding(horizontal = 16.dp, vertical = 4.dp),
        Arrangement.spacedBy(8.dp),
    ) {
        for (tab in tabs) {
            ToggleButton(
                tab == selected,
                { if (tab != selected) choose(tab) },
                Modifier.semantics { role = Role.RadioButton },
                colors = ToggleButtonDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
            ) { Text(tab.name) }
        }
    }
}
