package email.merle.android.compose

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts.OpenMultipleDocuments
import androidx.activity.result.contract.ActivityResultContracts.PickMultipleVisualMedia
import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.PickedFile
import email.merle.android.design.BarButton
import email.merle.android.design.Mark
import email.merle.android.design.extendedColors

/** What goes with the message, or how its text looks, above the keyboard. */
@Composable
fun ComposeBar(state: ComposeUiState, letter: Letter, toLetter: () -> Unit, onAction: (ComposeAction) -> Unit) {
    var isFormatting by rememberSaveable { mutableStateOf(false) }
    Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
        AnimatedContent(isFormatting, Modifier.fillMaxWidth().navigationBarsPadding().imePadding().padding(horizontal = 8.dp, vertical = 4.dp)) {
            if (it) {
                FormattingBar(letter, !state.isSending, { problem -> onAction(ComposeAction.Tell(problem)) }) { isFormatting = false }
            } else {
                ToolsBar(state, letter, {
                    isFormatting = true
                    toLetter()
                }, onAction)
            }
        }
    }
}

/** Files, formatting, encryption; and throwing the message away. */
@Composable
private fun ToolsBar(state: ComposeUiState, letter: Letter, format: () -> Unit, onAction: (ComposeAction) -> Unit) = Row(verticalAlignment = Alignment.CenterVertically) {
    var asksToDiscard by rememberSaveable { mutableStateOf(false) }
    AttachButton(!state.isSending) { onAction(ComposeAction.Attach(it)) }
    if (state.draft?.plain == false) BarButton(R.drawable.ic_type, R.string.formatting, !state.isSending, format)
    Box(Modifier.weight(1f)) { Encryption(state, onAction) }
    BarButton(R.drawable.ic_trash, R.string.delete_draft) {
        // What was typed last isn't in the state yet.
        val isBlank = state.state?.blank == true && state.attaching == 0 && letter.text.text.isBlank()
        if (isBlank) onAction(ComposeAction.Discard) else asksToDiscard = true
    }
    if (asksToDiscard) {
        AlertDialog(
            onDismissRequest = { asksToDiscard = false },
            title = { Text(stringResource(R.string.delete_draft_title)) },
            confirmButton = {
                TextButton({
                    asksToDiscard = false
                    onAction(ComposeAction.Discard)
                }, colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)) { Text(stringResource(R.string.delete)) }
            },
            dismissButton = { TextButton({ asksToDiscard = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

@Composable
private fun AttachButton(isEnabled: Boolean, attach: (List<PickedFile>) -> Unit) = Box {
    val resolver = LocalContext.current.contentResolver
    val photos = rememberLauncherForActivityResult(PickMultipleVisualMedia()) { picked -> attach(picked.map { PickedFile(resolver, it) }) }
    val files = rememberLauncherForActivityResult(OpenMultipleDocuments()) { picked -> attach(picked.map { PickedFile(resolver, it) }) }
    var isOpen by remember { mutableStateOf(false) }
    BarButton(R.drawable.ic_paperclip, R.string.attach, isEnabled) { isOpen = true }
    DropdownMenu(isOpen, { isOpen = false }, shape = MaterialTheme.shapes.medium, containerColor = MaterialTheme.colorScheme.surfaceContainerHigh) {
        DropdownMenuItem({ Text(stringResource(R.string.photos)) }, {
            isOpen = false
            photos.launch(PickVisualMediaRequest())
        })
        DropdownMenuItem({ Text(stringResource(R.string.files)) }, {
            isOpen = false
            files.launch(arrayOf("*/*"))
        })
    }
}

/** Whether the message goes out encrypted, which opens why. */
@Composable
private fun Encryption(state: ComposeUiState, onAction: (ComposeAction) -> Unit) {
    val draft = state.state ?: return
    val color = if (draft.encrypted) MaterialTheme.extendedColors.ok else MaterialTheme.colorScheme.onSurfaceVariant
    var isOpen by rememberSaveable { mutableStateOf(false) }
    TextButton({ isOpen = true }, ButtonDefaults.shapes(), enabled = !state.isSending, colors = ButtonDefaults.textButtonColors(contentColor = color)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Mark(R.drawable.ic_lock, LocalContentColor.current, size = 18.dp)
            Text(draft.encryptedOrNot, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.bodyMedium)
            Mark(R.drawable.ic_chevron_down, LocalContentColor.current, size = 14.dp)
        }
    }
    if (isOpen) EncryptionSheet(state, draft, { isOpen = false }, onAction)
}
