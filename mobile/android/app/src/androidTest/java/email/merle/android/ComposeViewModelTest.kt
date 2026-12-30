package email.merle.android

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.ui.text.TextRange
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.viewModelScope
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.compose.ComposeAction
import email.merle.android.compose.ComposeUiState.Ending
import email.merle.android.compose.ComposeViewModel
import email.merle.android.compose.Recipients
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.session.Link
import email.merle.android.session.SessionViewModel
import email.merle.core.DraftFile
import email.merle.core.FolderRole
import email.merle.core.Look
import email.merle.core.Mark
import email.merle.core.Person
import email.merle.core.RichText
import email.merle.core.ThreadSummary
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

private const val MAREK = "marek@example.org"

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

    private suspend fun reopened(mail: MailRepository, draft: ULong) = opened(ComposeViewModel(mail, SavedStateHandle()) { mail.openDraft(draft) })

    private fun ComposeViewModel.write(text: String) = letter.text.setTextAndPlaceCursorAtEnd(text)

    private fun ComposeViewModel.type(text: String, field: Recipients = Recipients.To) = typed.getValue(field).setTextAndPlaceCursorAtEnd(text)

    private fun ComposeViewModel.addresses(field: Recipients = Recipients.To) = uiState.value.people[field].orEmpty().map(Person::email)

    private val ComposeViewModel.id get() = checkNotNull(uiState.value.draft).id

    private suspend fun ComposeViewModel.ending() = uiState.until { it.ending != null }.ending

    private val ComposeViewModel.files get() = uiState.value.state?.files.orEmpty().map(DraftFile::name)

    /** One that can go out as it is. */
    private suspend fun letterToNora(mail: MailRepository) = writing(mail).apply {
        type("nora@example.org")
        subject.setTextAndPlaceCursorAtEnd("Lisbon")
        write("On Thursday.")
    }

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
        val marek = found.first { it.person.email == MAREK }.person
        model.on(ComposeAction.Add(marek, Recipients.To))
        assertEquals(listOf("nora@example.org", MAREK), model.addresses())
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
        assertEquals(Words.Said("Add a recipient to send the message."), mail.nextTold())

        model.type("nora@example.org")
        model.on(ComposeAction.Send())
        val state = model.uiState.until { it.asks }
        assertNull(state.ending)
        assertEquals("It has no subject. It mentions an attachment, and no file is attached.", state.state?.question)
        model.on(ComposeAction.Send(asItIs = true))
        assertEquals(Ending.Sent, model.ending())
        assertEquals(Words.Own(R.string.sending), mail.nextTold())
    }

    @Test
    fun aRefusalStaysOverTheMessageUntilItIsSentAgain() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            mail.signIn("bea@example.org", "secret", server.servers)
            val session = SessionViewModel(mail)
            session.isOnScreen(true)
            session.uiState.until { it.link == Link.InStep }
            val first = letterToNora(mail)
            first.on(ComposeAction.Attach(listOf(OtherApp(place.directory).picked("map.txt", "Pier 4".toByteArray()))))
            first.type("refused@example.org", Recipients.Cc)
            first.on(ComposeAction.Send())
            assertEquals(Ending.Sent, first.ending())
            val reason = mail.unsent.until { it.isNotEmpty() }.single().reason

            // Nobody tapped the notice: it is opened from Drafts.
            val again = reopened(mail, first.id)
            assertEquals(Words.Said(reason), again.uiState.value.failure)
            assertTrue(mail.unsent.value.isEmpty())
            again.on(ComposeAction.Remove(again.uiState.value.people.getValue(Recipients.Cc).single(), Recipients.Cc))
            again.uiState.until { it.failure == null }
            again.on(ComposeAction.Send())
            assertEquals(Ending.Sent, again.ending())
            eventually { server.sent.isNotEmpty() }
            val sent = server.sent.single()
            assertTrue(sent, "filename=\"map.txt\"" in sent && "Pier 4" in sent)
            session.isOnScreen(false)
        }
    }

    @Test
    fun aRefusedMessageThatIsGoneIsNotSpokenOfAgain() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            val account = mail.signIn("bea@example.org", "secret", server.servers)
            val job = launch { mail.sync(account) {} }
            val model = writing(mail)
            model.type("refused@example.org")
            model.on(ComposeAction.Send(asItIs = true))
            model.ending()
            mail.unsent.until { it.isNotEmpty() }
            mail.read { it.openDraft(model.id).discard() }
            assertTrue(ComposeViewModel(mail, SavedStateHandle()) { mail.openDraft(model.id) }.ending() is Ending.NotOpened)
            assertTrue(mail.unsent.value.isEmpty())
            job.cancel()
        }
    }

    @Test
    fun filesGoWithIt() = onMain {
        val mail = place.open(samples = 20u)
        val model = writing(mail)
        val app = OtherApp(place.directory)
        val names = app.picked("Passport names.pdf", ByteArray(48_000))
        model.on(ComposeAction.Attach(listOf(app.picked("lost.pdf"), app.picked(OtherApp.NAMELESS), names)))
        assertEquals(3, model.uiState.value.attaching)
        model.uiState.until { it.attaching == 0 }
        assertEquals(listOf("Passport names.pdf"), model.files)
        assertEquals(Words.Said("Merle can't read lost.pdf. Pick it again."), mail.nextTold())
        assertEquals(Words.Said("Merle can't read the file. Pick it again."), mail.nextTold())
        assertTrue(place.directory.list().orEmpty().none { it.startsWith("attaching-") })
        model.on(ComposeAction.Close)
        assertEquals(Ending.InDrafts, model.ending())

        val again = reopened(mail, model.id)
        val file = again.uiState.value.state?.files.orEmpty().single()
        assertEquals(48_000uL, file.size)
        again.on(ComposeAction.Detach(file))
        again.uiState.until { it.state?.files.orEmpty().isEmpty() }
    }

    @Test
    fun sendAndCloseWaitForAFileThatIsOnItsWay() = onMain {
        val mail = place.open(samples = 20u)
        val app = OtherApp(place.directory)
        for ((action, ending) in listOf(ComposeAction.Send() to Ending.Sent, ComposeAction.Close to Ending.InDrafts)) {
            val model = letterToNora(mail)
            val comes = app.stalls()
            model.on(ComposeAction.Attach(listOf(app.picked("map.png", ByteArray(2_000)))))
            model.on(action)
            delay(500)
            assertNull(model.uiState.value.ending)
            assertEquals(1, model.uiState.value.attaching)
            comes.countDown()
            assertEquals(ending, model.ending())
            assertEquals(listOf("map.png"), reopened(mail, model.id).files)
        }
    }

    @Test
    fun aFileThatCannotBeAttachedStopsSendButNotClose() = onMain {
        val mail = place.open(samples = 20u)
        val app = OtherApp(place.directory)
        val model = letterToNora(mail)
        val comes = app.stalls()
        model.on(ComposeAction.Attach(listOf(app.picked("lost.png"))))
        model.on(ComposeAction.Send())
        comes.countDown()
        assertEquals(Words.Said("Merle can't read lost.png. Pick it again."), mail.nextTold())
        delay(500)
        assertNull(model.uiState.value.ending)

        val comesToo = app.stalls()
        model.on(ComposeAction.Attach(listOf(app.picked("lost.png"))))
        model.on(ComposeAction.Close)
        comesToo.countDown()
        assertEquals(Ending.InDrafts, model.ending())
    }

    @Test
    fun aMessageThrownAwayIsNotSentOnceItsFileIsThere() = onMain {
        val mail = place.open(samples = 20u)
        val app = OtherApp(place.directory)
        val model = letterToNora(mail)
        val comes = app.stalls()
        model.on(ComposeAction.Attach(listOf(app.picked("map.png", ByteArray(2_000)))))
        model.on(ComposeAction.Send())
        model.on(ComposeAction.Discard)
        assertEquals(Ending.Gone, model.ending())
        comes.countDown()
        model.uiState.until { it.attaching == 0 }
        delay(500)
        assertEquals(Ending.Gone, model.uiState.value.ending)
        assertNull(withTimeoutOrNull(100) { mail.told.first() })
        assertTrue(draftsHere(mail).isEmpty())
    }

    @Test
    fun aMessageEndsOnce() = onMain {
        val mail = place.open(samples = 20u)
        val sent = letterToNora(mail)
        sent.on(ComposeAction.Send())
        sent.on(ComposeAction.Send())
        sent.on(ComposeAction.Close)
        assertEquals(Ending.Sent, sent.ending())
        val closed = letterToNora(mail)
        closed.on(ComposeAction.Close)
        closed.on(ComposeAction.Close)
        closed.on(ComposeAction.Send())
        assertEquals(Ending.InDrafts, closed.ending())
        delay(1_000)
        assertEquals(Ending.Sent, sent.uiState.value.ending)
        assertEquals(Ending.InDrafts, closed.uiState.value.ending)
        // Of the four that came too late, none is told of.
        assertEquals(Words.Own(R.string.sending), mail.nextTold())
        assertNull(withTimeoutOrNull(100) { mail.told.first() })
    }

    @Test
    fun returnTakesASuggestionOnlyForWhatIsTypedNow() = onMain {
        val mail = place.open(samples = 50u)
        suspend fun typing(text: String) = writing(mail).also { model ->
            model.type(text)
            model.uiState.until { it.suggestions.isNotEmpty() }
        }
        val first = typing("mar")
        first.on(ComposeAction.Enter(Recipients.To))
        assertEquals(listOf(MAREK), first.addresses())

        // Those for "mar" are still there, and Return comes before others are looked up.
        val fast = typing("mar")
        fast.type("nina@example.org")
        fast.on(ComposeAction.Enter(Recipients.To))
        assertEquals(listOf("nina@example.org"), fast.addresses())

        // An address already, though a longer one is known.
        val whole = typing("marek@example.or")
        whole.on(ComposeAction.Enter(Recipients.To))
        assertEquals(listOf("marek@example.or"), whole.addresses())
    }

    @Test
    fun boldTextIsBoldWhenItIsOpenedAgain() = onMain {
        val mail = place.open(samples = 20u)
        val model = writing(mail)
        model.write("On Thursday")
        model.letter.catchUp()
        model.letter.text.edit { selection = TextRange(3, 11) }
        model.letter.toggle(Look.Bold)
        model.on(ComposeAction.Close)
        assertEquals(Ending.InDrafts, model.ending())
        assertEquals(RichText("On Thursday", listOf(Mark(3u, 11u, Look.Bold))), reopened(mail, model.id).letter.body)
    }

    @Test
    fun aLeftScreenKeepsWhatIsWrittenAtOnce() = onMain {
        val mail = place.open(samples = 20u)
        val model = writing(mail)
        model.write("On")
        // For a moment after this nothing is kept by itself.
        model.uiState.until { it.state?.saved != null }
        model.write("On Thursday")
        model.keepNow().join()
        assertEquals("On Thursday", mail.read { it.openDraft(model.id).draft().fields.body.text })
    }

    @Test
    fun closingWhatNobodyWroteLeavesNothingAndDiscardingDeletes() = onMain {
        val mail = place.open(samples = 20u)
        val untouched = writing(mail)
        untouched.on(ComposeAction.Close)
        assertEquals(Ending.Gone, untouched.ending())

        val thrown = writing(mail)
        thrown.subject.setTextAndPlaceCursorAtEnd("Lisbon")
        eventually { draftsHere(mail).map(ThreadSummary::subject) == listOf("Lisbon") }
        thrown.on(ComposeAction.Discard)
        assertEquals(Ending.Gone, thrown.ending())
        assertTrue(draftsHere(mail).isEmpty())
    }

    @Test
    fun aDraftThatIsGoneSaysSo() = onMain {
        val mail = place.open(samples = 20u)
        val model = ComposeViewModel(mail, SavedStateHandle()) { mail.openDraft(4_711uL) }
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
        assertEquals(listOf("Lisbon"), list.uiState.until { it.draftsHere.isNotEmpty() }.draftsHere.map(ThreadSummary::subject))
    }
}
