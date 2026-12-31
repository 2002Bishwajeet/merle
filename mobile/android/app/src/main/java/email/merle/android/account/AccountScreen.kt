package email.merle.android.account

import android.graphics.ImageDecoder
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts.PickVisualMedia
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.account.AccountUiState.Connection
import email.merle.android.data.shown
import email.merle.android.design.Avatar
import email.merle.android.design.CardPage
import email.merle.android.design.FailureLine
import email.merle.android.design.Mark
import email.merle.android.design.PageRow
import email.merle.android.design.QuietButton
import email.merle.android.design.extendedColors
import email.merle.android.design.rowMark
import email.merle.android.design.timeOf
import email.merle.android.list.MailListViewModel
import email.merle.android.session.SessionViewModel
import email.merle.android.signin.SignInField
import email.merle.core.MailAccount
import java.time.Instant

@Composable
fun AccountScreen(viewModel: AccountViewModel, id: ULong, session: SessionViewModel, list: MailListViewModel, openServers: () -> Unit, close: () -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val signedIn by session.uiState.collectAsStateWithLifecycle()
    val mailboxes by list.uiState.collectAsStateWithLifecycle()
    // Drawn as it was while the page slides away, once it is removed.
    var last by remember { mutableStateOf<MailAccount?>(null) }
    val account = signedIn.accounts.firstOrNull { it.id == id }?.also { last = it }
    LaunchedEffect(account == null) { if (account == null && signedIn.accounts.isNotEmpty()) close() }
    BackHandler(state.isRemoving) {}
    AccountContent(state, account ?: last ?: return, signedIn.photos[id], mailboxes.inboxes(id).firstNotNullOfOrNull { it.updated }, viewModel.name) { action ->
        when (action) {
            AccountAction.Back -> if (!state.isRemoving) close()
            is AccountAction.UsePhoto -> viewModel.usePhoto(action.picture)
            AccountAction.RemovePhoto -> viewModel.removePhoto()
            AccountAction.OpenServers -> openServers()
            AccountAction.TestConnection -> viewModel.testConnection()
            AccountAction.AskToRemove -> viewModel.askToRemove()
            is AccountAction.Remove -> viewModel.remove(action.removes)
        }
    }
}

@Composable
fun AccountContent(state: AccountUiState, account: MailAccount, photo: ImageBitmap?, updated: Instant?, name: TextFieldState, onAction: (AccountAction) -> Unit) {
    val person = account.person
    CardPage(
        person.name,
        stringResource(R.string.back_to, stringResource(R.string.settings)),
        { onAction(AccountAction.Back) },
        if (updated == null) person.email else stringResource(R.string.updated, person.email, timeOf(updated)),
    ) {
        Photo(account, photo, onAction)
        SignInField(
            stringResource(R.string.name_others_see),
            name,
            Modifier.padding(start = 24.dp, top = 16.dp, end = 24.dp, bottom = 12.dp),
            prompt = person.email,
            capitalization = KeyboardCapitalization.Words,
            content = ContentType.PersonFullName,
        )
        PageRow(stringResource(R.string.servers_title), Modifier.clickable { onAction(AccountAction.OpenServers) }, end = rowMark())
        HorizontalDivider(Modifier.padding(horizontal = 24.dp))
        PageRow(stringResource(R.string.test_connection), Modifier.clickable { onAction(AccountAction.TestConnection) }.semantics { liveRegion = LiveRegionMode.Polite }, end = { Tested(state.connection) })
        (state.connection as? Connection.Failed)?.let { FailureLine(it.reason, Modifier.padding(start = 24.dp, end = 24.dp, bottom = 12.dp)) }
        HorizontalDivider(Modifier.padding(horizontal = 24.dp))
        PageRow(stringResource(R.string.remove_account_more), Modifier.clickable(!state.isRemoving) { onAction(AccountAction.AskToRemove) }, color = MaterialTheme.colorScheme.error)
    }
    val removal = state.removal ?: return
    AlertDialog(
        onDismissRequest = { onAction(AccountAction.Remove(false)) },
        title = { Text(stringResource(R.string.remove_account_title, person.name)) },
        text = { Text(removal.words.map { it.shown }.joinToString(" ")) },
        confirmButton = {
            TextButton({ onAction(AccountAction.Remove(true)) }, colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)) { Text(stringResource(R.string.remove_account)) }
        },
        dismissButton = { TextButton({ onAction(AccountAction.Remove(false)) }) { Text(stringResource(R.string.cancel)) } },
    )
}

@Composable
private fun Photo(account: MailAccount, photo: ImageBitmap?, onAction: (AccountAction) -> Unit) =
    FlowRow(Modifier.padding(start = 24.dp, top = 12.dp, end = 24.dp), Arrangement.spacedBy(12.dp), Arrangement.spacedBy(8.dp), itemVerticalAlignment = Alignment.CenterVertically) {
        val resolver = LocalContext.current.contentResolver
        val pick = rememberLauncherForActivityResult(PickVisualMedia()) { picked -> if (picked != null) onAction(AccountAction.UsePhoto(ImageDecoder.createSource(resolver, picked))) }
        Avatar(account.person, 72.dp, photo)
        QuietButton(stringResource(if (photo == null) R.string.add_photo else R.string.change_photo), icon = R.drawable.ic_image) { pick.launch(PickVisualMediaRequest(PickVisualMedia.ImageOnly)) }
        if (photo != null) TextButton({ onAction(AccountAction.RemovePhoto) }, ButtonDefaults.shapes()) { Text(stringResource(R.string.remove_photo)) }
    }

@Composable
private fun Tested(connection: Connection?) = when (connection) {
    Connection.Testing -> CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
    Connection.Works -> Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
        val ok = MaterialTheme.extendedColors.ok
        Mark(R.drawable.ic_circle_check, ok, size = 16.dp)
        Text(stringResource(R.string.connection_works), style = MaterialTheme.typography.bodyMedium, color = ok)
    }
    is Connection.Failed, null -> Unit
}
