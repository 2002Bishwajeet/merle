package email.merle.android.reader

import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedCard
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import email.merle.android.design.FailureLine
import email.merle.android.protection.ProtectionPage
import email.merle.android.protection.ProtectionSheet
import email.merle.core.AttachedFile
import email.merle.core.Body
import email.merle.core.FileKind
import email.merle.core.OpenedMessage

/** An open email: who it is from, how it is protected, and its text. */
@Composable
fun OpenMessage(message: OpenedMessage, state: ReaderUiState, onAction: (ReaderAction) -> Unit) {
    var sheet by rememberSaveable { mutableStateOf<ProtectionPage?>(null) }
    val protection = message.protection
    Column(Modifier.padding(start = 16.dp, top = 12.dp, end = 16.dp, bottom = 20.dp)) {
        SenderLine(message)
        if (protection != null) TrustLine(protection, { sheet = ProtectionPage.PROTECTION }, { sheet = ProtectionPage.KEY })
        if (message.canUnjunk) JunkNotice { onAction(ReaderAction.NotJunk) }
        ImagesNotice(message.images, { onAction(ReaderAction.LoadImages(message)) }, { onAction(ReaderAction.AlwaysLoadImages(message)) })
        message.invitation?.let { invitation ->
            val isAnswering = message.id in state.answering
            InvitationCard(invitation, isAnswering, { onAction(ReaderAction.AnswerInvitation(message, it)) }) { onAction(ReaderAction.OpenFile(message, calendarFile(it))) }
            val calendar = invitation.calendar?.let { state.files[FileId(message.id, it)] }
            if (calendar is FileState.Failed) FailureLine(calendar.reason, Modifier.padding(top = 8.dp))
        }
        Box(Modifier.padding(top = 12.dp)) {
            when (val body = message.body) {
                is Body.NotDownloaded -> MissingText(message.id in state.fetching) { onAction(ReaderAction.GetText(message)) }
                is Body.Text -> PlainText(body.paragraphs)
                is Body.Html -> {
                    // Mail is written for white paper, so in the dark it keeps a white page of its own.
                    val page = when {
                        isSystemInDarkTheme() -> Modifier.clip(MaterialTheme.shapes.medium).background(Color.White).padding(horizontal = 16.dp, vertical = 20.dp)
                        else -> Modifier
                    }
                    MailPage(body.page, message.images.areLoaded, page.fillMaxWidth())
                }
            }
        }
        if (message.attachments.isNotEmpty()) {
            OutlinedCard(Modifier.padding(top = 16.dp).fillMaxWidth(), MaterialTheme.shapes.medium) {
                message.attachments.forEachIndexed { position, file ->
                    if (position > 0) HorizontalDivider()
                    FileRow(message, file, state.files[FileId(message.id, file.id)], onAction)
                }
            }
        }
    }
    val page = sheet
    if (protection != null && page != null) {
        ProtectionSheet(protection, page, { sheet = it }, { sheet = null }) { key, decision -> onAction(ReaderAction.Decide(key, decision)) }
    }
}

/** The calendar an invitation was read from, which isn't among the email's own files. */
private fun calendarFile(id: ULong) = AttachedFile(id, "invitation.ics", 0uL, FileKind.OTHER, "text/calendar", here = false, opens = true)
