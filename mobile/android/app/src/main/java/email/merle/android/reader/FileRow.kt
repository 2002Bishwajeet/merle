package email.merle.android.reader

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.CreateDocument
import androidx.annotation.DrawableRes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.SavedFile
import email.merle.android.design.FailureLine
import email.merle.android.design.Mark
import email.merle.android.design.fileDetails
import email.merle.android.design.fileSize
import email.merle.android.design.isLargeText
import email.merle.core.AttachedFile
import email.merle.core.FileKind
import email.merle.core.OpenedMessage

/** An attached file, which a tap opens, and how getting it goes. */
@Composable
fun FileRow(message: OpenedMessage, file: AttachedFile, state: FileState?, onAction: (ReaderAction) -> Unit) = Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp)) {
    val buttons = @Composable { FileButtons(message, file, state is FileState.Getting, onAction) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        val opening = Modifier.clickable(onClickLabel = stringResource(R.string.open), role = Role.Button) { onAction(ReaderAction.OpenFile(message, file)) }
        FileName(file, Modifier.weight(1f).then(if (file.opens) opening else Modifier.semantics(mergeDescendants = true) {}))
        if (!isLargeText) buttons()
    }
    if (isLargeText) buttons()
    when (state) {
        is FileState.Getting -> FileProgress(state.written, file.size)
        is FileState.Failed -> FailureLine(state.reason, Modifier.padding(end = 12.dp, bottom = 12.dp))
        null -> Unit
    }
}

@Composable
private fun FileName(file: AttachedFile, modifier: Modifier) = Row(
    modifier.heightIn(min = 56.dp).padding(vertical = 8.dp),
    Arrangement.spacedBy(12.dp),
    Alignment.CenterVertically,
) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Mark(file.kind.icon, muted, size = 20.dp)
    Column {
        Text(file.name, style = MaterialTheme.typography.bodyLarge, maxLines = if (isLargeText) 4 else 2, overflow = TextOverflow.MiddleEllipsis)
        val details = if (file.kind == FileKind.IMAGE) fileDetails(file.name, file.size, stringResource(R.string.picture)) else fileDetails(file.name, file.size)
        val notes = listOfNotNull(
            details,
            stringResource(R.string.not_here_yet).takeIf { !file.here },
            stringResource(R.string.never_opened).takeIf { !file.opens },
        )
        for (note in notes) Text(note, style = MaterialTheme.typography.bodyMedium, color = muted)
    }
}

/** Where else the file can go, or the way to stop getting it. */
@Composable
private fun FileButtons(message: OpenedMessage, file: AttachedFile, isGetting: Boolean, onAction: (ReaderAction) -> Unit) = Row {
    val resolver = LocalContext.current.contentResolver
    val saving = rememberLauncherForActivityResult(CreateDocument(file.contentType)) { place ->
        if (place != null) onAction(ReaderAction.SaveFile(message, file, SavedFile(resolver, place)))
    }
    if (isGetting) {
        FileButton(R.drawable.ic_close, stringResource(R.string.stop_getting, file.name)) { onAction(ReaderAction.StopFile(message, file)) }
    } else {
        FileButton(R.drawable.ic_share_2, stringResource(R.string.share_file, file.name)) { onAction(ReaderAction.ShareFile(message, file)) }
        FileButton(R.drawable.ic_download, stringResource(R.string.save_file, file.name)) { saving.launch(file.name) }
    }
}

@Composable
private fun FileButton(@DrawableRes icon: Int, label: String, onClick: () -> Unit) = IconButton(onClick, IconButtonDefaults.shapes()) {
    Icon(painterResource(icon), label, tint = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun FileProgress(written: ULong, size: ULong) = Column(
    Modifier.padding(end = 12.dp, bottom = 12.dp).semantics(mergeDescendants = true) {},
    Arrangement.spacedBy(4.dp),
) {
    LinearProgressIndicator({ if (size == 0uL) 0f else (written.toFloat() / size.toFloat()).coerceAtMost(1f) }, Modifier.fillMaxWidth())
    Text(
        stringResource(R.string.count_of, fileSize(written), fileSize(size)),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@get:DrawableRes
private val FileKind.icon: Int
    get() = when (this) {
        FileKind.IMAGE -> R.drawable.ic_image
        FileKind.ARCHIVE -> R.drawable.ic_file_archive
        FileKind.DOCUMENT -> R.drawable.ic_file_text
        FileKind.OTHER -> R.drawable.ic_paperclip
    }
