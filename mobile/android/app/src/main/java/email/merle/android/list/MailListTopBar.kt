package email.merle.android.list

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Avatar
import email.merle.android.design.Mark

/** Search, which stays above the list, and whose mail this is, which opens the accounts. */
@Composable
fun MailListTopBar(state: MailListUiState, photo: ImageBitmap?, chooseAccount: () -> Unit, search: () -> Unit) = ListBar(start = 16.dp) {
    Surface(search, Modifier.weight(1f).semantics { role = Role.Button }, shape = CircleShape, color = MaterialTheme.colorScheme.surfaceContainerHigh) {
        Row(Modifier.heightIn(min = 56.dp).padding(horizontal = 20.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Mark(R.drawable.ic_search, MaterialTheme.colorScheme.onSurfaceVariant)
            Text(stringResource(R.string.search_mail), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
        }
    }
    val account = state.account ?: return@ListBar
    val label = stringResource(R.string.accounts)
    val whose = state.whose ?: account.person.email
    IconButton(chooseAccount, Modifier.semantics {
        contentDescription = label
        stateDescription = whose
    }) {
        if (state.showsAll && state.accounts.size > 1) Mark(R.drawable.ic_users, MaterialTheme.colorScheme.onSurface, size = 24.dp) else Avatar(account.person, photo = photo)
    }
}

/** What is over the list, as high whichever it is: the rows stay in their place. */
@Composable
fun ListBar(start: Dp, content: @Composable RowScope.() -> Unit) = Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
    Row(
        Modifier.statusBarsPadding().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal)).fillMaxWidth().heightIn(min = 72.dp).padding(start = start, end = 12.dp),
        Arrangement.spacedBy(4.dp),
        Alignment.CenterVertically,
        content,
    )
}
