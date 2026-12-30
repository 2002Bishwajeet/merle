package email.merle.android.list

import androidx.annotation.DrawableRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import email.merle.android.R
import email.merle.android.design.shortDay
import email.merle.android.design.timeOf
import email.merle.core.Folder
import email.merle.core.FolderRole
import java.time.LocalDate
import java.time.ZoneId

val Folder.canArchive get() = role !in setOf(FolderRole.ARCHIVE, FolderRole.TRASH, FolderRole.JUNK, FolderRole.DRAFTS)
val Folder.canTrash get() = role != FolderRole.TRASH

val Folder.title: String
    @Composable get() = when (role) {
        FolderRole.INBOX -> stringResource(R.string.inbox)
        FolderRole.SENT -> stringResource(R.string.sent)
        FolderRole.DRAFTS -> stringResource(R.string.drafts)
        FolderRole.TRASH -> stringResource(R.string.trash)
        FolderRole.ARCHIVE -> stringResource(R.string.archive_folder)
        FolderRole.JUNK -> stringResource(R.string.junk)
        FolderRole.OTHER -> name
    }

/** "2 unread, updated 8:49". */
val Folder.status: String
    @Composable get() {
        val unread = if (unread == 0uL) stringResource(R.string.all_read) else stringResource(R.string.unread_count, unread.toString())
        val updated = updated ?: return unread
        val isToday = updated.atZone(ZoneId.systemDefault()).toLocalDate() == LocalDate.now()
        return stringResource(R.string.updated, unread, if (isToday) timeOf(updated) else shortDay(updated))
    }

@get:DrawableRes
val Folder.icon: Int
    get() = when (role) {
        FolderRole.INBOX -> R.drawable.ic_inbox
        FolderRole.SENT -> R.drawable.ic_send
        FolderRole.DRAFTS -> R.drawable.ic_file_pen
        FolderRole.TRASH -> R.drawable.ic_trash
        FolderRole.ARCHIVE -> R.drawable.ic_archive
        FolderRole.JUNK -> R.drawable.ic_octagon_alert
        FolderRole.OTHER -> R.drawable.ic_folder
    }
