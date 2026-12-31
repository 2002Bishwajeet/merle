package email.merle.android.compose

import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.FailureLine
import email.merle.android.design.SendLaterSheet
import email.merle.android.design.isLargeText
import email.merle.android.design.timeOf
import email.merle.core.AnswerKind
import java.time.Instant
import kotlinx.coroutines.delay

private const val SLOW = 500L

/** A message being written: who it goes to, what it says and what goes with it, on one sheet. */
@Composable
fun ComposeContent(
    state: ComposeUiState,
    typed: Map<Recipients, TextFieldState>,
    subject: TextFieldState,
    letter: Letter,
    onAction: (ComposeAction) -> Unit,
) {
    val body = remember { FocusRequester() }
    Scaffold(
        topBar = { ComposeTopBar(state.state?.saved, state.draft != null && !state.isSending, onAction) },
        bottomBar = { if (state.draft != null) ComposeBar(state, letter, { body.requestFocus() }, onAction) },
        containerColor = MaterialTheme.colorScheme.surfaceContainer,
    ) { bars ->
        if (state.draft == null) Opening(Modifier.padding(bars)) else BoxWithConstraints(Modifier.fillMaxSize().padding(bars)) {
            Surface(Modifier.padding(horizontal = 8.dp).fillMaxSize(), MaterialTheme.shapes.extraLarge) {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    Letterhead(state, typed, subject, letter, body, Modifier.heightIn(min = this@BoxWithConstraints.maxHeight), onAction)
                }
            }
        }
    }
}

/** The sheet itself: a tap on what is empty of it goes on with the text. */
@Composable
private fun Letterhead(
    state: ComposeUiState,
    typed: Map<Recipients, TextFieldState>,
    subject: TextFieldState,
    letter: Letter,
    body: FocusRequester,
    modifier: Modifier,
    onAction: (ComposeAction) -> Unit,
) {
    val draft = state.draft ?: return
    val isAnswer = draft.answers.let { it != null && it.kind != AnswerKind.FORWARD } && draft.fields.to.isNotEmpty()
    // An answer shows who it goes to on one line until that is tapped.
    var isShort by rememberSaveable { mutableStateOf(isAnswer) }
    var focused by remember { mutableStateOf<Recipients?>(null) }
    val focus = remember { Recipients.entries.associateWith { FocusRequester() } }
    val toSubject = remember { FocusRequester() }
    // Once: turning the phone draws all of this anew.
    var isBegun by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        if (isBegun) return@LaunchedEffect
        isBegun = true
        when {
            draft.fields.to.isEmpty() -> focus.getValue(Recipients.To)
            draft.fields.subject.isEmpty() -> toSubject
            else -> body
        }.requestFocus()
    }
    val looksUp = focused != null && state.suggestions.isNotEmpty()
    Column(
        modifier.fillMaxWidth().clickable(remember { MutableInteractionSource() }, null) { body.requestFocus() }.padding(horizontal = 16.dp, vertical = 4.dp),
    ) {
        if (state.isTakenBack) {
            Text(stringResource(R.string.taken_back), Modifier.padding(vertical = 12.dp), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        state.failure?.let { FailureLine(it, Modifier.padding(vertical = 12.dp)) }
        if (isShort) {
            ShortRecipients(state.people) { isShort = false }
        } else {
            AddressFields(state.people, looksUp, !state.isSending, typed, focus, focused, { focused = it }, { toSubject.requestFocus() }, onAction)
        }
        HorizontalDivider()
        if (looksUp) {
            val field = focused ?: return@Column
            Suggestions(state.suggestions, typed.getValue(field).text.trim().toString(), state.isWhole) { onAction(ComposeAction.Add(it, field)) }
            return@Column
        }
        if (!isShort) {
            SubjectField(subject, toSubject, !state.isSending) { body.requestFocus() }
            HorizontalDivider()
        }
        DraftNotes(state.state?.notes.orEmpty())
        LetterField(letter, body, !state.isSending)
        for (file in state.state?.files.orEmpty()) DraftFileRow(file, !state.isSending) { onAction(ComposeAction.Detach(file)) }
        if (state.attaching > 0) AttachingRow(state.attaching)
        if (draft.signature.isNotEmpty()) {
            Text(
                draft.signature,
                Modifier.padding(top = 20.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        draft.answers?.let { AnsweredEmail(it) }
        Spacer(Modifier.size(12.dp))
    }
}

/** Shown while a message opens, once that takes long: a forward may have files to get first. */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun Opening(modifier: Modifier) = Box(modifier.fillMaxSize(), Alignment.Center) {
    var isSlow by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(SLOW)
        isSlow = true
    }
    val loading = stringResource(R.string.loading)
    if (isSlow) LoadingIndicator(Modifier.semantics { contentDescription = loading })
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ComposeTopBar(saved: Instant?, canSend: Boolean, onAction: (ComposeAction) -> Unit) = TopAppBar(
    title = {
        // The largest text leaves no room for it.
        if (saved != null && !isLargeText) {
            Text(
                stringResource(R.string.saved_at, timeOf(saved)),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
            )
        }
    },
    navigationIcon = {
        IconButton({ onAction(ComposeAction.Close) }, IconButtonDefaults.shapes()) { Icon(painterResource(R.drawable.ic_close), stringResource(R.string.close)) }
    },
    actions = {
        var picksTime by rememberSaveable { mutableStateOf(false) }
        IconButton({ picksTime = true }, IconButtonDefaults.shapes(), enabled = canSend) { Icon(painterResource(R.drawable.ic_calendar_clock), stringResource(R.string.send_later)) }
        if (picksTime) {
            SendLaterSheet({ picksTime = false }) {
                picksTime = false
                onAction(ComposeAction.Send(it))
            }
        }
        Button(
            { onAction(ComposeAction.Send()) },
            ButtonDefaults.shapes(ButtonDefaults.squareShape),
            Modifier.padding(end = 8.dp),
            enabled = canSend,
        ) {
            Icon(painterResource(R.drawable.ic_send), null, Modifier.size(18.dp))
            Spacer(Modifier.size(8.dp))
            Text(stringResource(R.string.send), maxLines = 1)
        }
    },
    colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
)
