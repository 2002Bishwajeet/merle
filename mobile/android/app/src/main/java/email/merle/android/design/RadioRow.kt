package email.merle.android.design

import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.material3.RadioButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp

/** One of the things to choose from that are all on the page. */
@Composable
fun RadioRow(title: String, isChosen: Boolean, note: String? = null, choose: () -> Unit) =
    PageRow(title, Modifier.selectable(isChosen, role = Role.RadioButton, onClick = choose), note, start = { RadioButton(isChosen, null, Modifier.size(24.dp)) })
