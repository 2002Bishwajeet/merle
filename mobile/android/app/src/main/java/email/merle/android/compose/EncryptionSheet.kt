package email.merle.android.compose

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.BottomSheet
import email.merle.android.design.QuietButton
import email.merle.android.protection.KeyReview
import email.merle.core.DraftState
import email.merle.core.RecipientKey

val DraftState.encryptedOrNot: String @Composable get() = stringResource(if (encrypted) R.string.encrypted else R.string.not_encrypted)

/** Behind "Not encrypted": why that is, who has a key, and looking for one that is missing. */
@Composable
fun EncryptionSheet(state: ComposeUiState, draft: DraftState, close: () -> Unit, onAction: (ComposeAction) -> Unit) {
    LaunchedEffect(Unit) { onAction(ComposeAction.CheckKeys) }
    // Whose key is being compared, on a page of its own.
    var reviewed by rememberSaveable { mutableStateOf<String?>(null) }
    val key = (state.recipients.firstOrNull { it.person.email == reviewed }?.key as? RecipientKey.NotInUse)?.key
    if (key != null) {
        BottomSheet(stringResource(R.string.review_key), close) {
            KeyReview(key, isNew = true) {
                reviewed = null
                onAction(ComposeAction.Decide(key, it))
            }
        }
        return
    }
    BottomSheet(draft.encryptedOrNot, close) {
        Text(draft.encryption, Modifier.padding(start = 8.dp, end = 8.dp, bottom = 8.dp), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        for (recipient in state.recipients) {
            val email = recipient.person.email
            RecipientRow(recipient)
            when (val its = recipient.key) {
                is RecipientKey.Missing -> KeySearch(recipient.given, its.domain, email in state.searched, state.unfound[email]) { onAction(ComposeAction.FindKey(recipient.person)) }
                is RecipientKey.NotInUse -> QuietButton(stringResource(R.string.review_key), Modifier.fillMaxWidth(), R.drawable.ic_key_round) { reviewed = email }
                is RecipientKey.Ready, is RecipientKey.Unusable -> Unit
            }
        }
        Row(
            Modifier.padding(top = 8.dp).toggleable(draft.encrypted, enabled = draft.encrypted || draft.canEncrypt, role = Role.Switch) { onAction(ComposeAction.Encrypt(it)) }
                .padding(horizontal = 8.dp).heightIn(min = 56.dp),
            Arrangement.spacedBy(16.dp),
            Alignment.CenterVertically,
        ) {
            Text(stringResource(R.string.encrypt), Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
            Switch(draft.encrypted, null, enabled = draft.encrypted || draft.canEncrypt)
        }
    }
}
