package email.merle.android.list

import androidx.annotation.DrawableRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.android.data.shown
import email.merle.android.design.timeOrDay
import email.merle.core.Folder
import email.merle.core.FolderRole

val Folder.words: Words
    get() = when (role) {
        FolderRole.INBOX -> Words.Own(R.string.inbox)
        FolderRole.SENT -> Words.Own(R.string.sent)
        FolderRole.DRAFTS -> Words.Own(R.string.drafts)
        FolderRole.TRASH -> Words.Own(R.string.trash)
        FolderRole.ARCHIVE -> Words.Own(R.string.archive_folder)
        FolderRole.JUNK -> Words.Own(R.string.junk)
        FolderRole.OTHER -> Words.Said(name)
    }

val Folder.title: String @Composable get() = words.shown

/** "2 unread, updated 8:49", which holds for all of them. */
val List<Folder>.status: String
    @Composable get() {
        val unread = sumOf(Folder::unread).let { if (it == 0uL) stringResource(R.string.all_read) else stringResource(R.string.unread_count, it.toString()) }
        val updated = mapNotNull(Folder::updated).minOrNull() ?: return unread
        return stringResource(R.string.updated, unread, timeOrDay(updated))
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
