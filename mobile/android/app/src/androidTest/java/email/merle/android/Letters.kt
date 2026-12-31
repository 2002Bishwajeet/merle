package email.merle.android

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.lifecycle.SavedStateHandle
import email.merle.android.compose.ComposeViewModel
import email.merle.android.compose.Recipients
import email.merle.android.data.MailRepository
import email.merle.core.ThreadSummary

// Messages that tests write below a screen.

suspend fun MailRepository.account(): ULong = read { it.accounts().single().id }

suspend fun MailRepository.draftsHere(): List<ThreadSummary> = account().let { id -> read { it.draftsHere(id) } }

suspend fun MailRepository.writing(saved: SavedStateHandle = SavedStateHandle()): ComposeViewModel {
    val account = account()
    return ComposeViewModel(this, saved) { read { it.write(account) } }.opened()
}

suspend fun MailRepository.reopened(draft: ULong, isUndone: Boolean = false) = ComposeViewModel(this, SavedStateHandle(), isUndone) { openDraft(draft) }.opened()

/** One about [subject] that can go out as it is. */
suspend fun MailRepository.letterToNora(subject: String = "Lisbon", saved: SavedStateHandle = SavedStateHandle()) = writing(saved).apply {
    type("nora@example.org")
    this.subject.setTextAndPlaceCursorAtEnd(subject)
    write("On Thursday.")
}

suspend fun ComposeViewModel.opened() = also { it.uiState.until { state -> state.draft != null } }

fun ComposeViewModel.write(text: String) = letter.text.setTextAndPlaceCursorAtEnd(text)

fun ComposeViewModel.type(text: String, field: Recipients = Recipients.To) = typed.getValue(field).setTextAndPlaceCursorAtEnd(text)

val ComposeViewModel.id get() = checkNotNull(uiState.value.draft).id

suspend fun ComposeViewModel.ending() = uiState.until { it.ending != null }.ending
