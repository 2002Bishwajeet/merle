package email.merle.android

import android.text.format.Formatter
import android.text.util.Linkify
import android.util.Patterns
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import email.merle.core.Body
import email.merle.core.MessageSummary
import email.merle.core.OpenedMessage
import email.merle.core.Protection
import email.merle.core.RemoteImages
import email.merle.core.TrustTone
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** A conversation: its letters on one white sheet, and what to do with them on the frame below. */
@Composable
fun ReaderScreen(reader: ReaderState, mail: Mail) {
    val colors = Merle.colors
    Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding()) {
        val back = stringResource(R.string.back_to, reader.folder.title)
        Row(
            Modifier.padding(start = 8.dp).heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp))
                .clickable(role = Role.Button, onClick = mail::close).semantics(mergeDescendants = true) { contentDescription = back }
                .padding(horizontal = 8.dp),
            Arrangement.spacedBy(12.dp),
            Alignment.CenterVertically,
        ) {
            Mark(R.drawable.ic_arrow_left, colors.ink, 24.dp)
            Text(reader.folder.title, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium, color = colors.ink)
        }
        val sheet = RoundedCornerShape(16.dp)
        Column(
            Modifier.weight(1f).fillMaxWidth().padding(horizontal = 8.dp).clip(sheet).background(colors.sheet).border(1.dp, colors.line, sheet)
                .verticalScroll(rememberScrollState()).padding(start = 16.dp, top = 20.dp, end = 16.dp, bottom = 32.dp),
        ) {
            reader.failure?.let {
                Text(it, Modifier.padding(bottom = 12.dp), style = MaterialTheme.typography.bodyMedium, color = colors.failed)
            }
            val conversation = reader.conversation ?: return@Column
            Row(Modifier.padding(bottom = 8.dp), Arrangement.spacedBy(8.dp)) {
                Text(
                    conversation.subject ?: stringResource(R.string.no_subject),
                    Modifier.weight(1f).semantics { heading() },
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.ink,
                )
                MarkButton(
                    if (conversation.starred) R.drawable.ic_star_fill else R.drawable.ic_star,
                    stringResource(if (conversation.starred) R.string.remove_star else R.string.star),
                    Modifier.size(22.dp, 28.dp).requiredSize(48.dp),
                    if (conversation.starred) colors.ink else colors.mute,
                ) { mail.star(reader) }
            }
            for (part in reader.parts) {
                when (part) {
                    is ReaderState.Part.Folded -> Folded(part.message) { mail.open(reader, part.message) }
                    is ReaderState.Part.More -> More(part.count, mail::showAll)
                    is ReaderState.Part.Open -> key(part.message.id) { Letter(part.message, reader, mail) }
                }
                if (part !is ReaderState.Part.Open || part.message.id != reader.newest?.id) HorizontalDivider(color = colors.line)
            }
        }
        Actions(reader, mail)
    }
}

@Composable
private fun Actions(reader: ReaderState, mail: Mail) = Row(
    Modifier.fillMaxWidth().padding(start = 11.dp, top = 8.dp, end = 24.dp, bottom = 8.dp),
    verticalAlignment = Alignment.CenterVertically,
) {
    if (reader.folder.canArchive) MarkButton(R.drawable.ic_archive, stringResource(R.string.archive)) { mail.archive(reader.thread) }
    if (reader.folder.canTrash) MarkButton(R.drawable.ic_trash, stringResource(R.string.delete)) { mail.trash(reader.thread) }
    Box {
        var isOpen by remember { mutableStateOf(false) }
        MarkButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { isOpen = true }
        DropdownMenu(isOpen, { isOpen = false }, shape = RoundedCornerShape(12.dp)) {
            DropdownMenuItem({ Text(stringResource(R.string.mark_unread)) }, { mail.markUnread(reader) })
        }
    }
    Spacer(Modifier.weight(1f))
    val hasMany = (reader.newest?.correspondents ?: 0uL) > 1uL
    val reply = stringResource(R.string.reply)
    val replyNotBuilt = stringResource(R.string.not_built, reply)
    EdgeButton({ mail.say(replyNotBuilt) }, padding = PaddingValues(horizontal = if (hasMany) 14.dp else 18.dp)) {
        if (!hasMany) Mark(R.drawable.ic_reply, Merle.colors.ink, 20.dp, Modifier.padding(end = 8.dp))
        Text(reply, style = MaterialTheme.typography.labelLarge, maxLines = 1)
    }
    if (hasMany && !isLargeText) {
        val all = stringResource(R.string.reply_all)
        val allNotBuilt = stringResource(R.string.not_built, all)
        EdgeButton({ mail.say(allNotBuilt) }, Modifier.padding(start = 8.dp)) { Text(all, style = MaterialTheme.typography.labelLarge, maxLines = 1) }
    }
}

/** An email of a conversation that isn't open. */
@Composable
private fun Folded(message: MessageSummary, open: () -> Unit) = Row(
    Modifier.fillMaxWidth().heightIn(min = 64.dp).clickable(onClickLabel = stringResource(R.string.open_message), role = Role.Button, onClick = open),
    Arrangement.spacedBy(12.dp),
    Alignment.CenterVertically,
) {
    Avatar(message.sender)
    Column {
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
            Text(message.sender.name, Modifier.weight(1f), Merle.colors.ink, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(message.date?.let { shortDay(it) }.orEmpty(), style = MaterialTheme.typography.bodySmall, color = Merle.colors.mute)
        }
        Text(
            if (message.encrypted) stringResource(R.string.encrypted_message) else message.snippet,
            style = MaterialTheme.typography.bodyMedium,
            color = Merle.colors.mute,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun More(count: Int, show: () -> Unit) = Row(
    Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button, onClick = show),
    Arrangement.spacedBy(12.dp),
    Alignment.CenterVertically,
) {
    Box(Modifier.width(40.dp.scaled), Alignment.Center) { Mark(R.drawable.ic_ellipsis, Merle.colors.mute, 20.dp) }
    Text(pluralStringResource(R.plurals.more_messages, count, count), style = MaterialTheme.typography.bodyMedium, color = Merle.colors.mute)
}

/** An open email: who it is from, how it is protected, and its text. */
@Composable
private fun Letter(message: OpenedMessage, reader: ReaderState, mail: Mail) {
    val colors = Merle.colors
    var sheet by rememberSaveable { mutableStateOf<ProtectionPage?>(null) }
    Column(Modifier.padding(top = 12.dp, bottom = 20.dp)) {
        Sender(message)
        message.protection?.let { TrustLine(it, { sheet = ProtectionPage.PROTECTION }, { sheet = ProtectionPage.KEY }) }
        Images(message.images, { mail.loadImages(reader, message) }, { mail.alwaysLoadImages(reader, message) })
        Box(Modifier.padding(top = 12.dp)) {
            when (val body = message.body) {
                is Body.NotDownloaded -> Text(stringResource(R.string.not_downloaded), style = reading, color = colors.mute)
                is Body.Text -> PlainText(body.text)
                is Body.Html -> {
                    // Mail is written for white paper, so in the dark it keeps a white page of its own.
                    val page = when {
                        isSystemInDarkTheme() -> Modifier.clip(RoundedCornerShape(12.dp)).background(Color.White).padding(horizontal = 16.dp, vertical = 20.dp)
                        else -> Modifier
                    }
                    MailPage(body.page, message.images.areLoaded, page.fillMaxWidth())
                }
            }
        }
        val context = LocalContext.current
        for (file in message.attachments) {
            Row(
                Modifier.padding(top = 16.dp).fillMaxWidth().background(colors.field, RoundedCornerShape(12.dp)).padding(12.dp).semantics(mergeDescendants = true) {},
                Arrangement.spacedBy(12.dp),
                Alignment.CenterVertically,
            ) {
                Mark(R.drawable.ic_paperclip, colors.mute, 20.dp)
                Text(file.name, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, color = colors.ink)
                Text(Formatter.formatShortFileSize(context, file.size.toLong()), style = MaterialTheme.typography.bodyMedium, color = colors.mute)
            }
        }
    }
    val protection = message.protection
    if (protection != null) {
        sheet?.let { page ->
            ProtectionSheet(protection, page, { sheet = it }, { sheet = null }) { key, decision -> mail.decide(reader, key, decision) }
        }
    }
}

@Composable
private fun Sender(message: OpenedMessage) = Row(Modifier.semantics(mergeDescendants = true) {}, Arrangement.spacedBy(12.dp)) {
    val colors = Merle.colors
    val isLarge = isLargeText
    val date = message.date?.let { stringResource(R.string.date_and_time, shortDay(it), timeOf(it)) }.orEmpty()
    val sentAt = @Composable { Text(date, style = MaterialTheme.typography.bodySmall, color = colors.mute) }
    if (!isLarge) Avatar(message.sender)
    Column {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(message.sender.name, Modifier.weight(1f), colors.ink, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold)
            if (!isLarge) sentAt()
        }
        if (isLarge) sentAt()
        for (line in listOfNotNull(message.sender.email.takeIf { it != message.sender.name }, message.recipients)) {
            Text(line, style = MaterialTheme.typography.bodyMedium, color = colors.mute)
        }
    }
}

@Composable
private fun TrustLine(protection: Protection, show: () -> Unit, review: () -> Unit) {
    val color = protection.tone.color
    Row(
        Modifier.padding(top = 4.dp).fillMaxWidth().heightIn(min = 48.dp)
            .clickable(onClickLabel = stringResource(R.string.show_protection), role = Role.Button, onClick = show),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.width(40.dp.scaled), Alignment.Center) { Mark(protection.tone.icon, color, 20.dp) }
        Text(
            // A line never starts with the dot between two things.
            protection.line.replace(" ·", "\u00A0·"),
            Modifier.padding(start = 12.dp).weight(1f, fill = false),
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = if (protection.tone == TrustTone.FAILED) FontWeight.Medium else FontWeight.Normal,
            color = color,
        )
        if (!protection.reviewKey) Mark(R.drawable.ic_chevron_right, color, 16.dp, Modifier.padding(start = 4.dp))
    }
    if (protection.reviewKey) {
        EdgeButton(review, Modifier.padding(start = 40.dp.scaled + 12.dp, bottom = 4.dp), RoundedCornerShape(8.dp), 36.dp) {
            Text(stringResource(R.string.review_key), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
        }
    }
}

@Composable
private fun Images(images: RemoteImages, load: () -> Unit, always: () -> Unit) {
    val style = MaterialTheme.typography.bodyMedium
    val note = when (images) {
        RemoteImages.NONE, RemoteImages.LOADED -> return
        RemoteImages.NEVER_IN_ENCRYPTED -> R.string.images_encrypted
        RemoteImages.NEVER_IN_JUNK -> R.string.images_junk
        RemoteImages.BLOCKED -> null
    }
    if (note != null) {
        Text(stringResource(note), Modifier.padding(top = 12.dp), style = style, color = Merle.colors.mute)
        return
    }
    val action = @Composable { word: Int, spoken: Int, act: () -> Unit ->
        val label = stringResource(spoken)
        Box(
            Modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(8.dp)).clickable(role = Role.Button, onClick = act)
                .semantics(mergeDescendants = true) { contentDescription = label }.padding(horizontal = 8.dp),
            Alignment.Center,
        ) { Text(stringResource(word), style = style, fontWeight = FontWeight.SemiBold, color = Merle.colors.ink) }
    }
    val blocked = @Composable { modifier: Modifier -> Text(stringResource(R.string.images_blocked), modifier, Merle.colors.mute, style = style) }
    if (isLargeText) {
        Column(Modifier.padding(top = 8.dp)) {
            blocked(Modifier)
            Column(Modifier.offset(x = (-8).dp)) {
                action(R.string.load, R.string.load_images, load)
                action(R.string.always_for_sender, R.string.always_load_images, always)
            }
        }
    } else {
        Row(Modifier.padding(top = 8.dp).offset(x = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            blocked(Modifier.weight(1f).offset(x = (-8).dp))
            action(R.string.load, R.string.load_images, load)
            action(R.string.always_for_sender, R.string.always_load_images, always)
        }
    }
}

private val paragraph = Regex("\\r?\\n[ \\t]*\\r?\\n\\s*")

/** Text as it was written, a paragraph at a time, with its web addresses as links. */
@Composable
private fun PlainText(text: String) = SelectionContainer {
    val link = TextLinkStyles(SpanStyle(Merle.colors.cta, textDecoration = TextDecoration.Underline))
    val plain = remember(text) { text.trim().split(paragraph) }
    // Looking for addresses in a long email takes longer than a frame, so its text shows first.
    val paragraphs by produceState(plain.map(::AnnotatedString), plain, link) {
        value = withContext(Dispatchers.Default) { plain.map { linked(it, link) } }
    }
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        for (part in paragraphs) Text(part, style = reading, color = Merle.colors.ink)
    }
}

/** [text] with its web and mail addresses as links. */
fun linked(text: String, style: TextLinkStyles? = null): AnnotatedString = buildAnnotatedString {
    var end = 0
    for (found in Patterns.WEB_URL.toRegex().findAll(text).filter { Linkify.sUrlMatchFilter.acceptMatch(text, it.range.first, it.range.last + 1) }) {
        // An address without a scheme is most often a file's name or two sentences with no space between.
        if (!found.value.startsWith("http://", true) && !found.value.startsWith("https://", true)) continue
        append(text, end, found.range.first)
        withLink(LinkAnnotation.Url(found.value, style)) { append(found.value) }
        end = found.range.last + 1
    }
    append(text, end, text.length)
}
