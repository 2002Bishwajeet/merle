package email.merle.android.list

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Avatar
import email.merle.android.design.Mark
import email.merle.android.design.TwoLines
import email.merle.android.design.isLargeText
import email.merle.android.design.scaled
import email.merle.core.Folder
import email.merle.core.MailAccount

/** Whose mail to show, adding another account, and the settings, at the account's picture. */
@Composable
fun AccountsMenu(isOpen: Boolean, state: MailListUiState, photos: Map<ULong, ImageBitmap>, close: () -> Unit, onAction: (MailListAction) -> Unit) = DropdownMenu(
    isOpen,
    close,
    shape = MaterialTheme.shapes.large,
    containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
) {
    val choose = { action: MailListAction ->
        close()
        onAction(action)
    }
    for (account in if (state.accounts.size > 1) listOf(null) + state.accounts else state.accounts) {
        val isSelected = state.scope == account?.id
        DropdownMenuItem(
            { TwoLines(account?.person?.name ?: stringResource(R.string.all_accounts), lineOf(account, state.inboxes(account?.id).sumOf(Folder::unread))) },
            { choose(MailListAction.ChooseAccount(account?.id)) },
            Modifier.semantics { selected = isSelected },
            leadingIcon = leading { if (account == null) Mark(R.drawable.ic_inbox, MaterialTheme.colorScheme.onSurfaceVariant) else Avatar(account.person, photo = photos[account.id]) },
            trailingIcon = if (isSelected) ({ Mark(R.drawable.ic_check, MaterialTheme.colorScheme.primary) }) else null,
        )
    }
    HorizontalDivider(Modifier.padding(vertical = 4.dp), color = MaterialTheme.colorScheme.outlineVariant)
    for ((icon, title, action) in listOf(Triple(R.drawable.ic_plus, R.string.add_account, MailListAction.AddAccount), Triple(R.drawable.ic_settings, R.string.settings, MailListAction.OpenSettings))) {
        DropdownMenuItem({ Text(stringResource(title)) }, { choose(action) }, leadingIcon = leading { Mark(icon, MaterialTheme.colorScheme.onSurfaceVariant) })
    }
}

/** As wide as an avatar, for the names to line up; the largest text has all the width. */
@Composable
private fun leading(mark: @Composable () -> Unit): (@Composable () -> Unit)? = if (isLargeText) null else ({ Box(Modifier.size(40.dp.scaled), Alignment.Center) { mark() } })

/** The address, unless that is the name already, and what is unread. */
@Composable
private fun lineOf(account: MailAccount?, unread: ULong): String {
    val email = account?.person?.run { email.takeIf { it != name } }
    return when {
        email == null -> if (unread == 0uL) stringResource(R.string.all_read) else stringResource(R.string.unread_count, unread.toString())
        unread == 0uL -> stringResource(R.string.account_all_read, email)
        else -> stringResource(R.string.account_unread, email, unread.toString())
    }
}
