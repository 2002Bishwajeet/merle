package email.merle.android

import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.viewModelScope
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.compose.ComposeAction
import email.merle.android.compose.ComposeUiState.Ending
import email.merle.android.compose.ComposeViewModel
import email.merle.android.compose.Recipients
import email.merle.android.data.MailRepository
import email.merle.android.data.Notice
import email.merle.android.data.Words
import email.merle.android.list.MailListViewModel
import email.merle.android.list.Place
import email.merle.android.navigation.DraftRoute
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionViewModel
import email.merle.core.Chosen
import email.merle.core.Leaving
import email.merle.core.ListAction
import email.merle.core.MailException
import email.merle.core.NoHandle
import email.merle.core.SyncNews
import email.merle.core.ThreadSummary
import email.merle.core.Undoable
import email.merle.core.Writing
import java.time.Duration
import java.time.Instant
import java.time.temporal.ChronoUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** What was handed over to be sent: undone, at a time, and waiting for the server. */
@RunWith(AndroidJUnit4::class)
class SendingTest {
    @get:Rule val place = TestMail()

    /** Whole seconds, as the store keeps them. */
    private val tomorrow = Instant.now().plus(1, ChronoUnit.DAYS).truncatedTo(ChronoUnit.SECONDS)

    private suspend fun MailRepository.leaving() = read { store -> store.scheduled() }.flatMap { group -> group.messages.map { it.id to group.leaving } }.toMap()

    private suspend fun MailRepository.sent(subject: String): ULong = letterToNora(subject).run {
        on(ComposeAction.Send())
        assertEquals(Ending.Sent, ending())
        id
    }

    /** Handed over to go out tomorrow. */
    private suspend fun MailRepository.scheduled(subject: String): ULong = letterToNora(subject).run {
        on(ComposeAction.Send(tomorrow))
        assertEquals(Ending.Scheduled(id, tomorrow), ending())
        id
    }

    private suspend fun MailListViewModel.until(words: Words) = uiState.until { it.notice?.words == words }.notice!!

    private suspend fun MailListViewModel.archiveNewest(mail: MailRepository): Notice {
        val inbox = mail.inbox()
        act(ListAction.Archive, inbox, mail.read { it.conversations(inbox, null).first().id })
        return until(Words.Counted(R.plurals.archived, 1))
    }

    /** How a screen is left before its message is there. */
    private val leaves = listOf<(ComposeViewModel) -> Unit>({ it.on(ComposeAction.Close) }, { it.viewModelScope.cancel() })

    private fun wontBeSent(subject: Words) = Words.Own(R.string.wont_be_sent, subject)

    @Test
    fun theSecondsToUndoAreCountedDown() {
        val leaves = Instant.ofEpochSecond(1_800_000_000)
        val notice = Notice(Words.Own(R.string.sending), draft = 7uL, leaves = leaves)
        // Ten seconds and a part of one, as the time it leaves is a whole second.
        val shown = listOf(10_900L, 10_000L, 9_900L, 1_200L, 300L).map { notice.wordsAt(leaves.minusMillis(it)) }
        assertEquals(listOf(10, 10, 9, 1, 1).map { Words.Own(R.string.sending_in, Words.Said("$it")) }, shown)
        assertEquals(Words.Own(R.string.sending), notice.wordsAt(leaves))
        assertTrue(notice.canUndo(leaves.minusMillis(300)) && !notice.canUndo(leaves))
        assertTrue(Notice(Words.Said("Scheduled"), draft = 7uL).canUndo(leaves) && !Notice(Words.Said("Sent")).canUndo(leaves))
    }

    @Test
    fun whatWasSentCanBeUndoneForAsLongAsSettingsSay() = onMain {
        val mail = place.open(samples = 50u)
        mail.read { it.setUndoSeconds(20u) }
        val list = mail.list()
        val before = Instant.now()
        val id = mail.sent("Lisbon")
        val notice = list.until(Words.Own(R.string.sending))
        assertEquals(id, notice.draft)
        val left = Duration.between(before, notice.leaves)
        assertTrue("$left", left >= Duration.ofSeconds(20) && Duration.between(Instant.now(), notice.leaves) <= Duration.ofSeconds(21))
        assertTrue("it can still be undone", mail.leaving().isEmpty())

        val again = mail.reopened(id, isUndone = true)
        assertEquals("Lisbon", again.subject.text.toString())
        assertFalse(again.uiState.value.isTakenBack)
        list.uiState.until { it.notice == null }
        again.on(ComposeAction.Close)
        assertEquals(Ending.InDrafts, again.ending())
        assertEquals(listOf("Lisbon"), mail.draftsHere().map(ThreadSummary::subject))
    }

    /** Its row in Drafts, in place of Undo. */
    @Test
    fun aMessageOpenedWhileItCanBeUndoneIsSaidToBeTakenBack() = onMain {
        val mail = place.open(samples = 50u)
        val again = mail.reopened(mail.sent("Lisbon"))
        assertTrue(again.uiState.value.isTakenBack && mail.sending.value.isEmpty())
    }

    @Test
    fun theUndoOfAMessageComesBackAfterAnotherNotice() = onMain {
        val mail = place.open(samples = 50u)
        mail.read { it.setUndoSeconds(30u) }
        val list = mail.list()
        val first = mail.sent("Lisbon")
        // The time each leaves is a whole second.
        val leaves = mail.sending.value.getValue(first)
        eventually { Instant.now().plusSeconds(30) > leaves.plusSeconds(1) }
        val second = mail.sent("Porto")
        list.uiState.until { it.notice?.draft == second }
        list.heard(list.archiveNewest(mail))
        assertEquals("the newest first", second, list.uiState.value.notice?.draft)
        assertTrue(list.uiState.value.notice!!.canUndo(Instant.now()))

        // Not over a message being written, but after it.
        list.isWriting(true)
        assertNull(list.uiState.value.notice)
        list.say(Words.Said("news"))
        list.heard(list.uiState.value.notice!!)
        assertNull(list.uiState.value.notice)
        mail.forget(second)
        list.isWriting(false)
        assertEquals(first, list.uiState.value.notice?.draft)
        mail.forget(first)
        list.uiState.until { it.notice == null }
    }

    @Test
    fun theNewsOfAMessageLeavesWhatElseCanBeUndone() = onMain {
        val mail = place.open(samples = 50u)
        val list = mail.list()
        fun news(draft: ULong) = Notice(Words.Own(R.string.message_sent), newsOf = draft)
        val archived = list.archiveNewest(mail)
        list.say(news(7uL))
        assertEquals(archived, list.uiState.value.notice)
        list.heard(archived)

        val id = mail.sent("Lisbon")
        list.uiState.until { it.notice?.draft == id }
        list.say(news(id + 1uL))
        assertEquals(id, list.uiState.value.notice?.draft)
        list.say(news(id))
        assertEquals(Words.Own(R.string.message_sent), list.uiState.value.notice?.words)
        // Once it can't be undone, the news of another shows.
        list.say(Notice(Words.Own(R.string.sending), draft = id, leaves = Instant.now()))
        list.say(news(id + 1uL))
        assertEquals(Words.Own(R.string.message_sent), list.uiState.value.notice?.words)
    }

    @Test
    fun aChangeNobodyCanTakeBackHasNoUndo() = onMain {
        val mail = object : MailRepository(place.directory, place.passwords, { KEY }, { it.addSampleMail(20u) }) {
            override suspend fun act(chosen: List<Chosen>, action: ListAction) = object : Undoable(NoHandle) {
                override fun canUndo() = false
                override fun changed() = chosen
            }
        }
        val list = mail.readList()
        list.act(ListAction.Archive, list.threads.take(1))
        assertFalse(list.until(Words.Counted(R.plurals.archived, 1)).canUndo(Instant.now()))
    }

    @Test
    fun whatWaitsForItsTimeIsListedAndOpensAgainAsADraft() = onMain {
        val mail = place.open(samples = 50u)
        val list = mail.list()
        val id = mail.scheduled("Lisbon")
        val state = list.uiState.until { it.scheduledCount == 1 }
        assertEquals(listOf("Lisbon"), state.scheduled.flatMap { it.messages }.map { it.subject })
        assertEquals(Leaving.At(tomorrow), state.scheduled.single().leaving)
        assertNull("nothing is being sent", mail.sending.value[id])

        val again = mail.reopened(id)
        assertTrue(again.uiState.value.isTakenBack)
        again.on(ComposeAction.Close)
        assertEquals(Ending.InDrafts, again.ending())
        list.uiState.until { it.scheduled.isEmpty() }
        assertEquals(listOf("Lisbon"), mail.draftsHere().map(ThreadSummary::subject))
    }

    /** The app was ended off the screen, after the message was handed over there. */
    @Test
    fun whatWasHandedOverStaysSoWhenItsScreenComesBack() = onMain {
        val mail = place.open(samples = 50u)
        for ((at, leaving) in listOf(tomorrow to Leaving.At(tomorrow), null to Leaving.WhenOnline)) {
            val saved = SavedStateHandle()
            val model = mail.letterToNora("Lisbon", saved)
            model.on(ComposeAction.Send(at))
            val kept = saved.keys().associateWith { saved.get<Any?>(it) }
            assertNull("it isn't handed over yet", model.uiState.value.ending)
            fun comesBack(isUndone: Boolean) = ComposeViewModel(mail, SavedStateHandle(kept), isUndone) { error("began another message") }
            model.ending()
            for (isUndone in listOf(true, false)) {
                assertEquals(Ending.Gone, comesBack(isUndone).ending())
                assertEquals(leaving, mail.leaving()[model.id])
            }
            // It went out meanwhile, or was deleted from Scheduled.
            mail.deleteScheduled(model.id)
            assertEquals(Ending.Gone, comesBack(isUndone = false).ending())
        }
    }

    /** Navigation keeps the route's draft where the screen keeps its own. */
    @Test
    fun aMessageOpenedFromScheduledIsNotTakenForOneThatComesBack() = onMain {
        val mail = place.open(samples = 50u)
        val id = mail.scheduled("Lisbon")
        val again = ComposeViewModel(mail, SavedStateHandle(mapOf(DraftRoute::draft.name to id.toLong()))) { mail.openDraft(id) }.opened()
        assertTrue(again.uiState.value.isTakenBack && mail.leaving().isEmpty())
    }

    /** Files are still copied for the first Send. */
    @Test
    fun theFirstChoiceOfWhenToSendCounts() = onMain {
        val mail = place.open(samples = 50u)
        val app = OtherApp(place.directory)
        val model = mail.letterToNora()
        model.subject.clearText()
        val comes = app.stalls()
        model.on(ComposeAction.Attach(listOf(app.picked("map.png", ByteArray(2_000)))))
        model.on(ComposeAction.Send())
        assertTrue(model.uiState.value.isSending)
        model.on(ComposeAction.Send(tomorrow))
        comes.countDown()
        assertFalse(model.uiState.until { it.question != null }.isSending)
        model.on(ComposeAction.SendAnyway)
        assertEquals(Ending.Sent, model.ending())
        assertTrue(mail.leaving().isEmpty())
    }

    /** Something is asked about it, and meanwhile the time comes. */
    @Test
    fun aTimePickedIsKeptWhileSomethingIsAskedAndRefusedOncePassed() = onMain {
        val mail = place.open(samples = 50u)
        val model = mail.letterToNora()
        model.subject.clearText()
        val soon = Instant.now().plusSeconds(2)
        model.on(ComposeAction.Send(soon))
        model.uiState.until { it.question != null }
        eventually { Instant.now() > soon }
        model.on(ComposeAction.SendAnyway)
        assertEquals(Words.Said("Pick a time that hasn't passed yet."), mail.nextTold())
        assertNull(model.uiState.value.ending)
        assertTrue(mail.leaving().isEmpty())

        model.on(ComposeAction.Send(tomorrow))
        model.uiState.until { it.question != null }
        model.on(ComposeAction.SendAnyway)
        assertEquals(Ending.Scheduled(model.id, tomorrow), model.ending())
    }

    @Test
    fun scheduledIsShownUntilAMailboxIsChosen() = onMain {
        val mail = place.open(samples = 50u)
        val saved = SavedStateHandle()
        val list = mail.list(saved)
        list.uiState.until { it.isRead }
        list.open(Place.SCHEDULED)
        assertEquals(Place.SCHEDULED, list.uiState.value.place)
        // The system ended the app meanwhile.
        val again = mail.list(saved)
        val state = again.uiState.until { it.isRead }
        assertEquals(Place.SCHEDULED, state.place)
        again.choose(state.folder!!)
        assertEquals(Place.MAIL, again.uiState.until { it.isRead }.place)
        assertEquals(Place.MAIL, mail.list(saved).uiState.value.place)
    }

    @Test
    fun aScheduledMessageGetsAnotherTimeOrIsDeleted() = onMain {
        val mail = place.open(samples = 50u)
        val list = mail.list()
        val id = mail.scheduled("Lisbon")
        val later = tomorrow.plusSeconds(3_600)
        list.reschedule(id, later, "tomorrow")
        list.until(Words.Own(R.string.scheduled_for, Words.Said("tomorrow")))
        assertEquals(mapOf<ULong, Leaving>(id to Leaving.At(later)), mail.leaving())
        list.reschedule(id, Instant.now().minusSeconds(60), "past")
        list.until(Words.Said("Pick a time that hasn't passed yet."))
        assertEquals(mapOf<ULong, Leaving>(id to Leaving.At(later)), mail.leaving())

        list.deleteScheduled(id)
        list.until(Words.Own(R.string.message_deleted))
        list.uiState.until { it.scheduled.isEmpty() }
        assertTrue(mail.draftsHere().isEmpty())
        // It is gone, and said to be.
        list.sendNow(id)
        list.until(Words.Said("This email isn't here anymore."))
        assertTrue(mail.sending.value.isEmpty())
    }

    @Test
    fun whatIsSentWithoutAServerIsQueued() = onMain {
        val mail = place.open(samples = 50u)
        val list = mail.list()
        val session = SessionViewModel(mail)
        val id = mail.scheduled("Lisbon")
        list.sendNow(id)
        assertFalse(list.until(Words.Own(R.string.sending)).canUndo(Instant.now()))
        list.uiState.until { state -> state.scheduled.map { it.leaving } == listOf(Leaving.WhenOnline) }
        session.hear(SyncNews.Queued(id))
        list.until(Words.Own(R.string.message_queued))
        // It is still handed over, and goes once the server is there.
        assertNotNull(mail.sending.value[id])
        session.hear(SyncNews.Sent(id))
        list.until(Words.Own(R.string.message_sent))
    }

    @Test
    fun whatIsNoLongerLeavingIsNotWaitedFor() = onMain {
        val mail = place.open(samples = 50u)
        val ids = listOf(mail.scheduled("Lisbon"), mail.scheduled("Porto"))
        ids.forEach { mail.sendNow(it) }
        assertEquals(ids.toSet(), mail.sending.value.keys)
        mail.reschedule(ids[0], tomorrow)
        mail.deleteScheduled(ids[1])
        assertTrue(mail.sending.value.isEmpty())
    }

    /** It was opened from Scheduled, and its screen was left before it was there. */
    @Test
    fun aMessageTakenOffItsTimeThatNobodyWaitsForIsSaid() = onMain {
        val mail = place.open(samples = 50u)
        for ((isUndone, subject) in listOf(false to "Lisbon", true to "")) {
            for (left in leaves) {
                val id = if (isUndone) mail.sent("Lisbon") else mail.scheduled("Lisbon")
                if (isUndone) assertEquals(Words.Own(R.string.sending), mail.nextTold())
                val goesOn = CompletableDeferred<Unit>()
                val model = ComposeViewModel(mail, SavedStateHandle(), isUndone) {
                    val writing = mail.openDraft(id)
                    if (subject.isEmpty()) mail.read { it.run { writing.change(writing.draft().fields.copy(subject = "")) } }
                    goesOn.await()
                    writing
                }
                left(model)
                goesOn.complete(Unit)
                val notice = mail.told.first()
                assertEquals(wontBeSent(if (subject.isEmpty()) Words.Own(R.string.no_subject) else Words.Said(subject)), notice.words)
                assertTrue(notice.interrupts)
                assertTrue(mail.sending.value.isEmpty() && mail.leaving().isEmpty())
                assertTrue(mail.draftsHere().isNotEmpty())
            }
        }

        // An ordinary draft wasn't to go anywhere.
        val draft = mail.letterToNora("Porto")
        draft.on(ComposeAction.Close)
        draft.ending()
        val left = ComposeViewModel(mail, SavedStateHandle()) { mail.openDraft(draft.id) }
        left.on(ComposeAction.Close)
        assertEquals(Ending.Gone, left.ending())
        assertNull(withTimeoutOrNull(500) { mail.told.first() })
    }

    /** Undo came too late, and its screen was closed before that was known. */
    @Test
    fun whatCannotBeOpenedIsSaidThoughNobodyWaitsForIt() = onMain {
        val mail = place.open(samples = 20u)
        for (left in leaves) {
            val goesOn = CompletableDeferred<Unit>()
            val model = ComposeViewModel(mail, SavedStateHandle(), isUndone = true) {
                goesOn.await()
                throw MailException.BeingSent("It is being sent.")
            }
            left(model)
            goesOn.complete(Unit)
            assertEquals(Words.Said("It is being sent."), mail.nextTold())
        }
    }

    @Test
    fun aMessageTakenOffItsTimeIsSaidEvenWhenItCannotBePutAway() = onMain {
        val mail = place.open(samples = 50u)
        val opened = mail.openDraft(mail.scheduled("Lisbon"))
        val goesOn = CompletableDeferred<Unit>()
        val model = ComposeViewModel(mail, SavedStateHandle()) {
            goesOn.await()
            object : Writing(NoHandle) {
                override fun draft() = opened.draft()
                override fun state() = opened.state()
                override fun takenBack() = opened.takenBack()
                override fun putAway(): Boolean = throw MailException.Store("The disk is full.")
            }
        }
        model.on(ComposeAction.Close)
        goesOn.complete(Unit)
        assertEquals(wontBeSent(Words.Said("Lisbon")), mail.nextTold())
        assertEquals(Words.Said("The disk is full."), mail.nextTold())
    }

    @Test
    fun whatHasToBeAnsweredComesOneAfterTheOther() = onMain {
        val mail = place.open(samples = 20u)
        val list = mail.list()
        list.isWriting(true)
        for (words in listOf("first", "second")) mail.tell(Notice(Words.Said(words), interrupts = true))
        val first = list.until(Words.Said("first"))
        // Nothing else takes its place before it is answered.
        list.say(Words.Said("news"))
        delay(100)
        assertEquals(first, list.uiState.value.notice)
        list.heard(first)
        list.until(Words.Said("second"))
        // After the message it is news like any other.
        list.isWriting(false)
        list.say(Words.Said("news"))
        assertEquals(Words.Said("news"), list.uiState.value.notice?.words)
    }

    /** Whoever is typed last is only looked at once Send was tapped. */
    @Test
    fun aMessageThatWasToBeEncryptedIsNotSentInTheClearUnasked() = onMain {
        val mail = place.open(samples = 50u)
        val model = mail.writing()
        model.type("ines@example.org")
        model.subject.setTextAndPlaceCursorAtEnd("Lisbon")
        val without = "Everyone needs a key before Merle can encrypt. nora@example.org has none that Merle knows."
        val asked = listOf(Triple(null, "nora@example.org", without), Triple(tomorrow, "carol@example.net", "Bcc recipients can't read encrypted mail."))
        for ((at, address, why) in asked) {
            model.uiState.until { it.state?.encrypted == true }
            model.type(address, Recipients.Bcc)
            model.on(ComposeAction.Send(at))
            val state = model.uiState.until { it.question != null }
            assertEquals("It won't be encrypted. $why", state.question)
            assertTrue(state.state?.encrypted == false && mail.leaving().isEmpty() && mail.sending.value.isEmpty())
            model.on(ComposeAction.DontSend)
            if (at == null) model.on(ComposeAction.Remove(state.people.getValue(Recipients.Bcc).single(), Recipients.Bcc))
        }
        // Said to be fine, and shown as it is, it goes.
        model.on(ComposeAction.SendAnyway)
        assertEquals(Ending.Scheduled(model.id, tomorrow), model.ending())
    }

    /** It came over the list, and Compose was tapped before it was read. */
    @Test
    fun whatHasToBeAnsweredIsStillThereOverAMessage() = onMain {
        val mail = place.open(samples = 20u)
        val list = mail.list()
        mail.tell(Notice(Words.Said("won't be sent"), interrupts = true))
        val notice = list.until(Words.Said("won't be sent"))
        list.isWriting(true)
        assertEquals(notice, list.uiState.value.notice)
        list.heard(notice)
        assertNull(list.uiState.value.notice)
    }

    /** Send was tapped, and the phone locked before all of it was copied. */
    @Test
    fun whatIsHandedOverAfterTheAppLeftGoesOutAtOnce() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            mail.signIn("bea@example.org", "secret", server.servers)
            mail.read { it.setUndoSeconds(30u) }
            val session = SessionViewModel(mail)
            session.isOnScreen(true)
            session.uiState.until { it.link == Link.InStep }
            val app = OtherApp(place.directory)
            val model = mail.letterToNora()
            val comes = app.stalls()
            model.on(ComposeAction.Attach(listOf(app.picked("map.txt", "Pier 4".toByteArray()))))
            model.on(ComposeAction.Send())
            session.isOnScreen(false)
            delay(500)
            assertTrue("it isn't handed over yet", server.sent.isEmpty() && server.imapClients > 0)
            comes.countDown()
            eventually { server.sent.size == 1 }
            assertTrue("Pier 4" in server.sent.single())
            eventually { server.imapClients == 0 }
        }
    }

    @Test
    fun leavingTheAppSendsWhatCouldBeUndoneAndKeepsTheTimeOfTheRest() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            mail.signIn("bea@example.org", "secret", server.servers)
            mail.read { it.setUndoSeconds(30u) }
            val session = SessionViewModel(mail)
            session.isOnScreen(true)
            session.uiState.until { it.link == Link.InStep }
            val later = mail.scheduled("Lisbon")
            mail.sent("Porto")
            delay(500)
            assertTrue("it can be undone", server.sent.isEmpty())
            session.isOnScreen(false)
            eventually { server.sent.size == 1 && server.imapClients == 0 }
            assertTrue("Porto" in server.sent.single())
            assertEquals(mapOf<ULong, Leaving>(later to Leaving.At(tomorrow)), mail.leaving())
        }
    }

    /** To pick a file, say: the user comes back from there, and still finds Undo. */
    @Test
    fun theTimeToUndoGoesOnWhileMerleOpenedAnotherApp() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            mail.signIn("bea@example.org", "secret", server.servers)
            mail.read { it.setUndoSeconds(6u) }
            val session = SessionViewModel(mail)
            session.isOnScreen(true)
            session.uiState.until { it.link == Link.InStep }
            val list = mail.list()
            val id = mail.sent("Lisbon")
            session.isOnScreen(false, forAnother = true)
            delay(1_000)
            session.isOnScreen(true)
            assertTrue(list.until(Words.Own(R.string.sending)).run { draft == id && canUndo(Instant.now()) })
            val again = mail.reopened(id, isUndone = true)

            again.on(ComposeAction.Send())
            again.ending()
            val leaves = mail.sending.value.getValue(id)
            session.isOnScreen(false, forAnother = true)
            eventually { server.sent.isNotEmpty() }
            assertTrue("nobody came back in time", Instant.now() >= leaves)
            eventually { server.imapClients == 0 }
            assertEquals(1, server.sent.size)
        }
    }

    /** It was handed over by an earlier run of the app, which this one knows only from the store. */
    @Test
    fun aMessageGoesOutAtItsTimeAndIsNotCutOffWhenTheAppIsLeft() = onMain {
        FakeMailServer("secret").use { server ->
            val before = place.open()
            before.signIn("bea@example.org", "secret", server.servers)
            val soon = Instant.now().plusSeconds(4)
            val id = before.letterToNora("Lisbon").run {
                on(ComposeAction.Send(soon))
                ending()
                id
            }
            val goesOn = server.stalls()
            val mail = place.open()
            val session = SessionViewModel(mail)
            session.isOnScreen(true)
            eventually { mail.leaving()[id] is Leaving.OnItsWay }
            assertTrue(Instant.now() >= soon.truncatedTo(ChronoUnit.SECONDS))
            session.isOnScreen(false)
            delay(500)
            // Not even when the sync itself can't get through just then.
            session.hear(SyncNews.Waiting("no network"))
            delay(500)
            assertTrue("it is still being sent", server.imapClients > 0)
            goesOn.countDown()
            eventually { server.imapClients == 0 }
            assertEquals(1, server.sent.size)

            session.isOnScreen(true)
            eventually { server.imapClients > 0 }
            delay(500)
            assertTrue(mail.leaving().isEmpty() && mail.unsent.value.isEmpty() && mail.draftsHere().isEmpty())
            assertEquals("it isn't sent again", 1, server.sent.size)
            session.isOnScreen(false)
        }
    }

    @Test
    fun whatAnEarlierRunOfTheAppSentGoesOutWhenItIsLeftToo() = onMain {
        FakeMailServer("secret").use { server ->
            val before = place.open()
            before.signIn("bea@example.org", "secret", server.servers)
            before.read { it.setUndoSeconds(30u) }
            before.sent("Porto")
            val session = SessionViewModel(place.open())
            session.isOnScreen(true)
            session.uiState.until { it.link == Link.InStep }
            session.isOnScreen(false)
            eventually { server.sent.size == 1 && server.imapClients == 0 }
        }
    }

    @Test
    fun withoutAPasswordItIsSaidWhyNothingGoesOut() = onMain {
        val mail = place.open(samples = 20u)
        mail.read { it.setUndoSeconds(5u) }
        val list = mail.list()
        val session = SessionViewModel(mail)
        session.uiState.until { it.phase != Phase.Opening }
        session.isOnScreen(true)
        val id = mail.sent("Lisbon")
        val leaves = list.until(Words.Own(R.string.sending)).leaves
        val said = list.until(Words.Said("This phone no longer has the password of bea@example.org."))
        assertTrue(said.newsOf == id && Instant.now() >= leaves)
        session.isOnScreen(false)
    }

    /** It is on its way: Undo comes too late, and says so. */
    @Test
    fun whatLeftCannotBeUndone() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            mail.signIn("bea@example.org", "secret", server.servers)
            val session = SessionViewModel(mail)
            session.isOnScreen(true)
            session.uiState.until { it.link == Link.InStep }
            val goesOn = server.stalls()
            val id = mail.sent("Lisbon")
            mail.sendUndoableNow()
            eventually { mail.leaving()[id] is Leaving.OnItsWay }
            val late = ComposeViewModel(mail, SavedStateHandle(), isUndone = true) { mail.openDraft(id) }
            assertTrue(late.ending() is Ending.NotOpened)
            goesOn.countDown()
            eventually { server.sent.size == 1 }
            session.isOnScreen(false)
        }
    }
}
