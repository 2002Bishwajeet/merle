package email.merle.android.reader

import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.FloatingToolbarDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.android.design.FailureLine
import email.merle.android.design.fullMoment
import email.merle.android.list.MailListViewModel
import email.merle.android.list.title
import email.merle.core.AnswerKind
import email.merle.core.UnsubscribeWay

/** A conversation over [list], which does what takes the conversation out of it. */
@Composable
fun ReaderScreen(viewModel: ReaderViewModel, list: MailListViewModel, isLeft: Boolean, answer: (message: ULong, AnswerKind) -> Unit, close: () -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    // Android's own Back closes the reader too, which then stays until its animation ends.
    LaunchedEffect(isLeft) { if (isLeft) viewModel.leave() }
    val leave = {
        viewModel.leave()
        close()
    }
    val activity = LocalActivity.current
    val context = LocalContext.current
    val resources = LocalResources.current
    val printer = remember(activity) { activity?.let(::MailPrinter) }
    val ready = state.ready.firstOrNull()
    LaunchedEffect(ready) {
        if (ready == null) return@LaunchedEffect
        viewModel.files.handedOver(ready)
        if (!context.handOver(ready)) list.say(Words.Own(R.string.no_app, Words.Said(ready.file.name)))
    }
    ReaderContent(state) { action ->
        when (action) {
            is ReaderAction.Open -> viewModel.open(action.message)
            is ReaderAction.LoadImages -> viewModel.loadImages(action.message)
            is ReaderAction.AlwaysLoadImages -> viewModel.alwaysLoadImages(action.message)
            is ReaderAction.Decide -> viewModel.decide(action.key, action.decision)
            is ReaderAction.GetText -> viewModel.fetchAgain(action.message.id)
            ReaderAction.ShowAll -> viewModel.showAll()
            ReaderAction.Star -> viewModel.star()
            is ReaderAction.Answer -> state.conversation?.messages?.lastOrNull()?.let { answer(it.id, action.kind) }
            ReaderAction.Back -> leave()
            ReaderAction.Archive -> {
                leave()
                list.archive(viewModel.thread, viewModel.folder)
            }
            ReaderAction.Trash -> {
                leave()
                list.trash(viewModel.thread, viewModel.folder)
            }
            ReaderAction.MarkUnread -> {
                leave()
                state.newestHere?.let { list.markUnread(it.folder, it.id) }
            }
            is ReaderAction.Snooze -> {
                leave()
                list.snooze(viewModel.thread, viewModel.folder, action.until, action.shown)
            }
            is ReaderAction.Move -> {
                leave()
                list.move(viewModel.thread, viewModel.folder, action.to)
            }
            ReaderAction.Junk -> {
                leave()
                list.junk(viewModel.thread, viewModel.folder)
            }
            ReaderAction.NotJunk -> {
                leave()
                state.folder?.let { list.notJunk(viewModel.thread, it) }
            }
            is ReaderAction.OpenFile -> viewModel.files.open(action.message.id, action.file)
            is ReaderAction.ShareFile -> viewModel.files.share(action.message.id, action.file)
            is ReaderAction.SaveFile -> viewModel.files.save(action.message.id, action.file, action.to)
            is ReaderAction.StopFile -> viewModel.files.stop(FileId(action.message.id, action.file.id))
            is ReaderAction.AnswerInvitation -> viewModel.answerInvitation(action.message, action.answer)
            is ReaderAction.Unsubscribe -> when (val way = action.message.wayOut?.way) {
                null -> Unit
                is UnsubscribeWay.Page -> if (!context.browse(way.address.toUri())) list.say(Words.Own(R.string.no_app, Words.Said(way.address)))
                is UnsubscribeWay.Call, is UnsubscribeWay.Mail -> viewModel.unsubscribe(action.message)
            }
            is ReaderAction.Print -> {
                val message = action.message
                val subject = message.subject ?: resources.getString(R.string.no_subject)
                printer?.print(printedPage(message, subject, message.date?.let { fullMoment(context, it) }.orEmpty(), resources.getString(R.string.attachments)), subject)
            }
        }
    }
}

/** A conversation: its letters on one sheet, and what to do with them floating over it. */
@Composable
fun ReaderContent(state: ReaderUiState, onAction: (ReaderAction) -> Unit) = Scaffold(
    topBar = { ReaderTopBar(state, onAction) },
    containerColor = MaterialTheme.colorScheme.surfaceContainer,
) { bars ->
    Box(Modifier.fillMaxSize().padding(top = bars.calculateTopPadding())) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(start = 8.dp, end = 8.dp, bottom = bars.calculateBottomPadding() + 104.dp)) {
            state.failure?.let { FailureLine(it, Modifier.padding(16.dp)) }
            if (state.conversation != null) {
                Surface(Modifier.fillMaxWidth(), MaterialTheme.shapes.extraLarge) {
                    Column(Modifier.padding(top = 20.dp)) {
                        Text(
                            state.conversation.subject ?: stringResource(R.string.no_subject),
                            Modifier.padding(start = 16.dp, end = 16.dp, bottom = 8.dp).semantics { heading() },
                            style = MaterialTheme.typography.titleLarge,
                        )
                        for (part in state.parts) {
                            when (part) {
                                is ReaderUiState.Part.Folded -> FoldedMessage(part.message) { onAction(ReaderAction.Open(part.message)) }
                                is ReaderUiState.Part.More -> MoreMessages(part.count) { onAction(ReaderAction.ShowAll) }
                                is ReaderUiState.Part.Open -> key(part.message.id) { OpenMessage(part.message, state, onAction) }
                            }
                            if (part !is ReaderUiState.Part.Open || part.message.id != state.newest?.id) HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                        }
                    }
                }
            }
        }
        ReaderToolbar(state, onAction, Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(bottom = FloatingToolbarDefaults.ScreenOffset))
    }
}

@Composable
private fun ReaderTopBar(state: ReaderUiState, onAction: (ReaderAction) -> Unit) = TopAppBar(
    title = {},
    navigationIcon = {
        IconButton({ onAction(ReaderAction.Back) }, IconButtonDefaults.shapes()) {
            Icon(painterResource(R.drawable.ic_arrow_left), if (state.isFound) stringResource(R.string.back) else stringResource(R.string.back_to, state.folder?.title.orEmpty()))
        }
    },
    actions = {
        val isStarred = state.conversation?.starred ?: return@TopAppBar
        IconButton({ onAction(ReaderAction.Star) }, IconButtonDefaults.shapes()) {
            Icon(painterResource(if (isStarred) R.drawable.ic_star_fill else R.drawable.ic_star), stringResource(if (isStarred) R.string.remove_star else R.string.star))
        }
    },
    colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
)
