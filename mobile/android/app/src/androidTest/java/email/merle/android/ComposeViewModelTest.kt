package email.merle.android

import android.net.Uri
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.viewModelScope
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.compose.ComposeAction
import email.merle.android.compose.ComposeUiState.Ending
import email.merle.android.compose.ComposeViewModel
import email.merle.android.compose.Recipients
import email.merle.android.data.MailRepository
import email.merle.android.data.PickedFile
import email.merle.android.data.Words
import email.merle.core.DraftFile
import email.merle.core.DraftSummary
import email.merle.core.FolderRole
import email.merle.core.Person
import email.merle.core.SendQuestion
import java.io.File
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class ComposeViewModelTest {
    @get:Rule val place = TestMail()

    private suspend fun account(mail: MailRepository) = mail.read { it.accounts().single().id }

    private suspend fun draftsHere(mail: MailRepository) = account(mail).let { id -> mail.read { it.draftsHere(id) } }

    private suspend fun writing(mail: MailRepository, saved: SavedStateHandle = SavedStateHandle()): ComposeViewModel {
        val account = account(mail)
        return opened(ComposeViewModel(mail, saved) { mail.read { it.write(account) } })
    }

    private suspend fun opened(model: ComposeViewModel) = model.also { it.uiState.until { state -> state.draft != null } }

    private suspend fun reopened(mail: MailRepository, draft: ULong) = opened(ComposeViewModel(mail, SavedStateHandle()) { mail.read { it.openDraft(draft) } })

    private fun ComposeViewModel.write(text: String) = letter.text.setTextAndPlaceCursorAtEnd(text)

    private fun ComposeViewModel.type(text: String, field: Recipients = Recipients.To) = typed.getValue(field).setTextAndPlaceCursorAtEnd(text)

    private fun ComposeViewModel.addresses(field: Recipients = Recipients.To) = uiState.value.people[field].orEmpty().map(Person::email)

    private val ComposeViewModel.id get() = checkNotNull(uiState.value.draft).id

    private suspend fun ComposeViewModel.ending() = uiState.until { it.ending != null }.ending

    @Test
    fun whatIsWrittenIsThereAgainAfterTheSystemEndedTheApp() = onMain {
        val mail = place.open(samples = 20u)
        val saved = SavedStateHandle()
        val first = writing(mail, saved)
        first.subject.setTextAndPlaceCursorAtEnd("Lisbon")
        first.write("On Thursday 🥐")
        first.type("nora@example.org")
        // Nobody closes it: it is kept by itself.
        eventually { draftsHere(mail).singleOrNull()?.snippet?.contains("🥐") == true && mail.read { it.openDraft(first.id).draft().fields.to.size } == 1 }
        first.viewModelScope.cancel()

        val again = opened(ComposeViewModel(mail, saved) { error("began another message") })
        assertEquals("Lisbon", again.subject.text.toString())
        assertEquals("On Thursday 🥐", again.letter.body.text)
        assertEquals(listOf("nora@example.org"), again.addresses())
    }

    @Test
    fun peopleComeFromWhatIsTyped() = onMain {
        val model = writing(place.open(samples = 50u))
        model.type("nora@example.org, mar")
        val found = model.uiState.until { it.suggestions.isNotEmpty() }.suggestions
        assertEquals(listOf("nora@example.org"), model.addresses())
        assertEquals("mar", model.typed.getValue(Recipients.To).text.toString())
        val marek = found.first { it.person.email == "marek@example.org" }.person
        model.on(ComposeAction.Add(marek, Recipients.To))
        assertEquals(listOf("nora@example.org", "marek@example.org"), model.addresses())
        assertEquals("", model.typed.getValue(Recipients.To).text.toString())
        assertTrue(model.uiState.value.suggestions.isEmpty())
        model.on(ComposeAction.Remove(marek, Recipients.To))
        assertEquals(listOf("nora@example.org"), model.addresses())

        model.type("ada@example.org", Recipients.Cc)
        model.on(ComposeAction.Leave(Recipients.Cc))
        assertEquals(listOf("ada@example.org"), model.addresses(Recipients.Cc))
    }

    @Test
    fun whatCannotGoStaysAndSaysWhy() = onMain {
        val mail = place.open(samples = 20u)
        val model = writing(mail)
        model.write("The plan is attached.")
        model.on(ComposeAction.Send())
        assertNotNull(model.uiState.until { it.problem != null }.problem)
        model.on(ComposeAction.Told)

        model.type("nora@example.org")
        model.on(ComposeAction.Send())
        val state = model.uiState.until { it.asks }
        assertNull(state.problem)
        assertNull(state.ending)
        assertEquals(listOf(SendQuestion.NO_SUBJECT, SendQuestion.FORGOTTEN_ATTACHMENT), state.state?.questions)
        model.on(ComposeAction.Send(asItIs = true))
        assertEquals(Ending.Sent, model.ending())
        assertEquals(Words.Own(R.string.sending), withTimeout(5_000) { mail.told.first() })
    }

    @Test
    fun aRefusalStaysOverTheMessageUntilItChanges() = onMain {
        val mail = place.open(samples = 20u)
        val account = account(mail)
        val model = opened(ComposeViewModel(mail, SavedStateHandle(), "nobody has that address") { mail.read { it.write(account) } })
        assertEquals(Words.Said("nobody has that address"), model.uiState.value.failure)
        model.write("Is this you?")
        model.uiState.until { it.failure == null }
    }

    @Test
    fun filesGoWithIt() = onMain {
        val mail = place.open(samples = 20u)
        val model = writing(mail)
        val file = File(place.directory, "Passport names.pdf").apply { writeBytes(ByteArray(48_000)) }
        val picked = PickedFile(InstrumentationRegistry.getInstrumentation().targetContext.contentResolver, Uri.fromFile(file))
        model.on(ComposeAction.Attach(listOf(picked)))
        assertEquals(listOf("Passport names.pdf"), model.uiState.until { it.files.isNotEmpty() }.files.map(DraftFile::name))
        file.delete()
        model.on(ComposeAction.Attach(listOf(picked)))
        assertEquals(Words.Own(R.string.cannot_read_file, Words.Said("Passport names.pdf")), model.uiState.until { it.problem != null }.problem)
        assertTrue(place.directory.list().orEmpty().none { it.startsWith("attaching-") })
        model.on(ComposeAction.Close)
        assertEquals(Ending.InDrafts, model.ending())

        val again = reopened(mail, model.id)
        assertEquals(listOf(48_000uL), again.uiState.value.files.map(DraftFile::size))
        again.on(ComposeAction.Detach(again.uiState.value.files.single()))
        again.uiState.until { it.files.isEmpty() }
    }

    @Test
    fun closingWhatNobodyWroteLeavesNothingAndDiscardingDeletes() = onMain {
        val mail = place.open(samples = 20u)
        val untouched = writing(mail)
        untouched.on(ComposeAction.Close)
        assertEquals(Ending.Gone, untouched.ending())

        val thrown = writing(mail)
        thrown.subject.setTextAndPlaceCursorAtEnd("Lisbon")
        eventually { draftsHere(mail).map(DraftSummary::subject) == listOf("Lisbon") }
        thrown.on(ComposeAction.Discard)
        assertEquals(Ending.Gone, thrown.ending())
        assertTrue(draftsHere(mail).isEmpty())
    }

    @Test
    fun aDraftThatIsGoneSaysSo() = onMain {
        val mail = place.open(samples = 20u)
        val model = ComposeViewModel(mail, SavedStateHandle()) { mail.read { it.openDraft(4_711uL) } }
        assertTrue(model.ending() is Ending.NotOpened)
    }

    @Test
    fun draftsShowTheOnesOnThisPhone() = onMain {
        val mail = place.open(samples = 50u)
        val model = writing(mail)
        model.subject.setTextAndPlaceCursorAtEnd("Lisbon")
        model.on(ComposeAction.Close)
        model.ending()
        val list = mail.list()
        val folders = list.uiState.until { it.lines.isNotEmpty() }.folders
        assertTrue(list.uiState.value.draftsHere.isEmpty())
        list.choose(folders.first { it.role == FolderRole.DRAFTS })
        assertEquals(listOf("Lisbon"), list.uiState.until { it.draftsHere.isNotEmpty() }.draftsHere.map(DraftSummary::subject))
    }
}
