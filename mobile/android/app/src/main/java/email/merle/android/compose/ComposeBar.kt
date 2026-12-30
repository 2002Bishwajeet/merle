package email.merle.android.compose

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts.OpenMultipleDocuments
import androidx.activity.result.contract.ActivityResultContracts.PickMultipleVisualMedia
import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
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
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.PickedFile
import email.merle.android.design.Mark
import email.merle.android.design.extendedColors

/** What goes with the message, or how its text looks, above the keyboard. */
@Composable
fun ComposeBar(state: ComposeUiState, letter: Letter, toLetter: () -> Unit, onAction: (ComposeAction) -> Unit) {
    var isFormatting by rememberSaveable { mutableStateOf(false) }
    Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
        AnimatedContent(isFormatting, Modifier.fillMaxWidth().navigationBarsPadding().imePadding().padding(horizontal = 8.dp, vertical = 4.dp)) {
            if (it) {
                FormattingBar(letter, { problem -> onAction(ComposeAction.Tell(problem)) }) { isFormatting = false }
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
    AttachButton { onAction(ComposeAction.Attach(it)) }
    if (state.draft?.plain == false) BarButton(R.drawable.ic_type, R.string.formatting, format)
    Box(Modifier.weight(1f)) { Encryption(state) { onAction(ComposeAction.Encrypt(it)) } }
    BarButton(R.drawable.ic_trash, R.string.delete_draft) {
        val isBlank = state.state?.saved == null && state.files.isEmpty() && letter.text.text.isEmpty()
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
private fun AttachButton(attach: (List<PickedFile>) -> Unit) = Box {
    val resolver = LocalContext.current.contentResolver
    val photos = rememberLauncherForActivityResult(PickMultipleVisualMedia()) { picked -> attach(picked.map { PickedFile(resolver, it) }) }
    val files = rememberLauncherForActivityResult(OpenMultipleDocuments()) { picked -> attach(picked.map { PickedFile(resolver, it) }) }
    var isOpen by remember { mutableStateOf(false) }
    BarButton(R.drawable.ic_paperclip, R.string.attach) { isOpen = true }
    DropdownMenu(isOpen, { isOpen = false }, containerColor = MaterialTheme.colorScheme.surfaceContainerHigh) {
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

/** Whether the message goes out encrypted, and a way to change that. */
@Composable
private fun Encryption(state: ComposeUiState, encrypt: (Boolean) -> Unit) {
    val draft = state.state ?: return
    val color = if (draft.encrypted) MaterialTheme.extendedColors.ok else MaterialTheme.colorScheme.onSurfaceVariant
    var isOpen by remember { mutableStateOf(false) }
    TextButton({ isOpen = true }, ButtonDefaults.shapes(), colors = ButtonDefaults.textButtonColors(contentColor = color)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Mark(R.drawable.ic_lock, color, size = 18.dp)
            Text(
                stringResource(if (draft.encrypted) R.string.encrypted else R.string.not_encrypted),
                Modifier.weight(1f, fill = false),
                style = MaterialTheme.typography.bodyMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Mark(R.drawable.ic_chevron_down, color, size = 14.dp)
        }
    }
    DropdownMenu(isOpen, { isOpen = false }, containerColor = MaterialTheme.colorScheme.surfaceContainerHigh) {
        DropdownMenuItem(
            { Text(stringResource(R.string.encrypt)) },
            {
                isOpen = false
                encrypt(!draft.encrypted)
            },
            Modifier.semantics {
                role = Role.Checkbox
                toggleableState = ToggleableState(draft.encrypted)
            },
            trailingIcon = if (draft.encrypted) ({ Mark(R.drawable.ic_circle_check, MaterialTheme.extendedColors.ok) }) else null,
            enabled = draft.encrypted || draft.canEncrypt,
        )
    }
}

@Composable
fun BarButton(@DrawableRes icon: Int, @StringRes label: Int, onClick: () -> Unit) =
    IconButton(onClick, IconButtonDefaults.shapes()) { Icon(painterResource(icon), stringResource(label), Modifier.size(24.dp)) }
