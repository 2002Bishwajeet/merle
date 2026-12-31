package email.merle.android.list

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Avatar
import email.merle.android.design.BottomSheet
import email.merle.android.design.Mark
import email.merle.android.design.isLargeText
import email.merle.android.design.scaled
import email.merle.core.Folder
import email.merle.core.MailAccount

/** Whose mail to show, adding another account, and the settings. */
@Composable
fun AccountsSheet(state: MailListUiState, photos: Map<ULong, ImageBitmap>, close: () -> Unit, choose: (MailListAction) -> Unit) = BottomSheet(stringResource(R.string.accounts), close) {
    val all = if (state.accounts.size > 1) listOf(null) + state.accounts else state.accounts
    Column(verticalArrangement = Arrangement.spacedBy(ListItemDefaults.SegmentedGap)) {
        all.forEachIndexed { position, account ->
            val isSelected = state.scope == account?.id
            SegmentedListItem(
                selected = isSelected,
                onClick = { choose(MailListAction.ChooseAccount(account?.id)) },
                shapes = ListItemDefaults.segmentedShapes(position, all.size + 2),
                modifier = Modifier.fillMaxWidth(),
                leadingContent = leading { if (account == null) Mark(R.drawable.ic_inbox, LocalContentColor.current) else Avatar(account.person, photo = photos[account.id]) },
                trailingContent = if (isSelected) ({ Mark(R.drawable.ic_check, MaterialTheme.colorScheme.primary) }) else null,
                supportingContent = { Text(lineOf(account, state.inboxes(account?.id).sumOf(Folder::unread))) },
            ) { Text(account?.person?.name ?: stringResource(R.string.all_accounts)) }
        }
        val ways = listOf(Triple(R.drawable.ic_plus, R.string.add_account, MailListAction.AddAccount), Triple(R.drawable.ic_settings, R.string.settings, MailListAction.OpenSettings))
        ways.forEachIndexed { position, (icon, title, action) ->
            SegmentedListItem(
                onClick = { choose(action) },
                shapes = ListItemDefaults.segmentedShapes(all.size + position, all.size + ways.size),
                modifier = Modifier.fillMaxWidth(),
                leadingContent = leading { Mark(icon, LocalContentColor.current) },
            ) { Text(stringResource(title)) }
        }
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
