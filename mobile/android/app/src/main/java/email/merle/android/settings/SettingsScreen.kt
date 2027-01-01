package email.merle.android.settings

import android.os.Build
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.design.Avatar
import email.merle.android.design.CardPage
import email.merle.android.design.ChoiceRow
import email.merle.android.design.PageRow
import email.merle.android.design.ToggleRow
import email.merle.android.design.isLargeText
import email.merle.android.design.rowIcon
import email.merle.android.design.rowMark
import email.merle.android.session.SessionViewModel
import email.merle.core.MailAccount

@Composable
fun SettingsScreen(viewModel: SettingsViewModel, session: SessionViewModel, go: (SettingsAction) -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val signedIn by session.uiState.collectAsStateWithLifecycle()
    SettingsContent(state, signedIn.accounts, signedIn.photos) { action ->
        when (action) {
            is SettingsAction.SetUndoSeconds -> viewModel.setUndoSeconds(action.seconds)
            is SettingsAction.HideMail -> viewModel.hideMail(action.hides)
            else -> go(action)
        }
    }
}

/** The accounts, and what holds for all of them. */
@Composable
fun SettingsContent(state: SettingsUiState, accounts: List<MailAccount>, photos: Map<ULong, ImageBitmap>, onAction: (SettingsAction) -> Unit) =
    CardPage(stringResource(R.string.settings), stringResource(R.string.back_to, stringResource(R.string.inbox)), { onAction(SettingsAction.Back) }, isPlain = true) {
        for (account in accounts) AccountRow(account, photos[account.id]) { onAction(SettingsAction.OpenAccount(account.id)) }
        PageRow(stringResource(R.string.add_account), Modifier.clickable { onAction(SettingsAction.AddAccount) }, start = unlessLarge(rowIcon(R.drawable.ic_plus)))
        Spacer(Modifier.height(16.dp))
        Way(R.string.appearance, R.drawable.ic_palette, stringResource(state.appearance.title)) { onAction(SettingsAction.OpenAppearance) }
        Way(R.string.inbox, R.drawable.ic_inbox) { onAction(SettingsAction.OpenInbox) }
        Way(R.string.notifications, R.drawable.ic_bell) { onAction(SettingsAction.OpenNotifications) }
        state.undoSeconds?.let { seconds ->
            ChoiceRow(
                stringResource(R.string.undo_send),
                ((5u..30u step 5).toList() + seconds).distinct().sorted(),
                seconds,
                { stringResource(R.string.seconds, it.toString()) },
                stringResource(R.string.undo_send_line),
                unlessLarge(rowIcon(R.drawable.ic_clock)),
            ) { onAction(SettingsAction.SetUndoSeconds(it)) }
        }
        val note = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) R.string.hide_mail_line else R.string.hide_mail_secure_line
        ToggleRow(stringResource(R.string.hide_mail), state.hidesMail, stringResource(note), start = unlessLarge(rowIcon(R.drawable.ic_eye_off))) { onAction(SettingsAction.HideMail(it)) }
        Way(R.string.about, R.drawable.ic_info) { onAction(SettingsAction.OpenAbout) }
    }

@Composable
private fun AccountRow(account: MailAccount, photo: ImageBitmap?, open: () -> Unit) {
    val person = account.person
    PageRow(person.name, Modifier.clickable(onClick = open), person.email.takeIf { it != person.name }, start = unlessLarge { Avatar(person, photo = photo) }, end = rowMark())
}

@Composable
private fun Way(title: Int, icon: Int, value: String? = null, open: () -> Unit) =
    PageRow(stringResource(title), Modifier.clickable(onClick = open), value = value, start = unlessLarge(rowIcon(icon)), end = rowMark())

/** The largest text has all the width. */
@Composable
private fun unlessLarge(start: @Composable () -> Unit) = if (isLargeText) null else start
