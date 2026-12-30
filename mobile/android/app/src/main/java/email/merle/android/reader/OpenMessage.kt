package email.merle.android.reader

import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.color
import email.merle.android.design.reading
import email.merle.android.protection.ProtectionPage
import email.merle.android.protection.ProtectionSheet
import email.merle.core.Body
import email.merle.core.OpenedMessage

/** An open email: who it is from, how it is protected, and its text. */
@Composable
fun OpenMessage(message: OpenedMessage, onAction: (ReaderAction) -> Unit) {
    var sheet by rememberSaveable { mutableStateOf<ProtectionPage?>(null) }
    val protection = message.protection
    Column(Modifier.padding(start = 16.dp, top = 12.dp, end = 16.dp, bottom = 20.dp)) {
        SenderLine(message)
        if (protection != null) TrustLine(protection, { sheet = ProtectionPage.PROTECTION }, { sheet = ProtectionPage.KEY })
        ImagesNotice(message.images, { onAction(ReaderAction.LoadImages(message)) }, { onAction(ReaderAction.AlwaysLoadImages(message)) })
        Box(Modifier.padding(top = 12.dp)) {
            when (val body = message.body) {
                is Body.NotDownloaded -> Text(stringResource(R.string.not_downloaded), style = reading, color = MaterialTheme.colorScheme.onSurfaceVariant)
                is Body.Text -> PlainText(body.text)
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
        for (file in message.attachments) AttachmentRow(file)
    }
    val page = sheet
    if (protection != null && page != null) {
        ProtectionSheet(protection, page, { sheet = it }, { sheet = null }) { key, decision -> onAction(ReaderAction.Decide(key, decision)) }
    }
}
