package email.merle.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.reader.meetingTimes
import email.merle.android.session.Link
import email.merle.android.session.SessionViewModel
import email.merle.core.InvitationAnswer
import email.merle.core.MeetingTime
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.CompletableDeferred
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

private val INVITATION = """
    From: Marek <marek@example.org>
    To: bea@example.org
    Subject: The programme
    Message-ID: <programme@fake>
    MIME-Version: 1.0
    Content-Type: text/calendar; charset=utf-8; method=REQUEST

    BEGIN:VCALENDAR
    VERSION:2.0
    METHOD:REQUEST
    BEGIN:VEVENT
    UID:programme@fake
    DTSTAMP:20261229T100000Z
    SEQUENCE:0
    DTSTART:20990112T140000Z
    DTEND:20990112T150000Z
    SUMMARY:The programme
    ORGANIZER;CN=Marek:mailto:marek@example.org
    ATTENDEE;RSVP=TRUE:mailto:bea@example.org
    END:VEVENT
    END:VCALENDAR

""".trimIndent().replace("\n", "\r\n")

private val NEWSLETTER = """
    From: News <news@list.example>
    To: bea@example.org
    Subject: July
    Message-ID: <july@fake>
    List-Unsubscribe: <mailto:leave@list.example?subject=Off>

    Hello.

""".trimIndent().replace("\n", "\r\n")

/** Answering an invitation and leaving a list, which go on when the reader is left. */
@RunWith(AndroidJUnit4::class)
class InvitationTest {
    @get:Rule val place = TestMail()

    /** Signed in to [server], with a sync that waits for news. */
    private suspend fun inStep(server: FakeMailServer): Pair<MailRepository, SessionViewModel> {
        val mail = place.open()
        mail.signedIn(server)
        val session = SessionViewModel(mail)
        session.isOnScreen(true)
        session.uiState.until { it.link == Link.InStep }
        return mail to session
    }

    private val context = InstrumentationRegistry.getInstrumentation().targetContext

    @Test
    fun aMeetingShowsInThePhonesTimeAndOneOfWholeDaysWithoutAny() {
        val at = MeetingTime.At(Instant.parse("2027-01-12T02:00:00Z"))
        assertTrue("7:30" in meetingTimes(context, at, null, ZoneId.of("Asia/Kolkata")))
        val tokyo = meetingTimes(context, at, MeetingTime.At(Instant.parse("2027-01-12T03:15:00Z")), ZoneId.of("Asia/Tokyo"))
        assertTrue(tokyo, "11:00" in tokyo && "12:15" in tokyo)

        for (zone in listOf("Pacific/Kiritimati", "Pacific/Pago_Pago").map(ZoneId::of)) {
            val days = meetingTimes(context, MeetingTime.Day(2027, 1u, 12u), MeetingTime.Day(2027, 1u, 14u), zone)
            assertTrue(days, "12" in days && "14" in days && ":" !in days)
            val local = meetingTimes(context, MeetingTime.Local(2027, 1u, 12u, 9u, 15u), null, zone)
            assertTrue(local, "9:15" in local && "12" in local)
        }
    }

    @Test
    fun anAnswerGoesToTheOrganiserAndShows() = onMain {
        FakeMailServer("secret").use { server ->
            server.inbox += "The programme"
            server.letters[1] = ServedLetter.whole(INVITATION)
            val (mail, session) = inStep(server)
            val reader = mail.readerOf("The programme")
            val message = reader.uiState.until { it.newest?.invitation != null }.newest!!
            assertNotNull(message.invitation?.answers)
            assertNull(message.invitation?.answer)
            reader.answerInvitation(message, InvitationAnswer.ACCEPTED)
            assertEquals(Words.Own(R.string.sending), mail.nextTold())
            assertEquals(Words.Own(R.string.message_sent), mail.nextTold())
            session.isOnScreen(false)
            val answer = server.sent.single()
            assertTrue(answer, "To: " in answer && "marek@example.org" in answer && "PARTSTAT=ACCEPTED" in answer)
            assertEquals(InvitationAnswer.ACCEPTED, reader.uiState.until { it.newest?.invitation?.answer != null }.newest?.invitation?.answer)
            assertTrue(mail.sending.value.isEmpty())
        }
    }

    @Test
    fun anAnswerGivenOfflineSaysWhenItGoes() = onMain {
        FakeMailServer("secret").use { server ->
            server.inbox += "The programme"
            server.letters[1] = ServedLetter.whole(INVITATION)
            val (mail, session) = inStep(server)
            val reader = mail.readerOf("The programme")
            val message = reader.uiState.until { it.newest?.invitation != null }.newest!!
            session.isOnScreen(false)
            eventually { server.imapClients == 0 }
            server.close()
            session.isOnScreen(true)
            session.uiState.until { it.link is Link.Waiting }
            reader.answerInvitation(message, InvitationAnswer.ACCEPTED)
            assertEquals(Words.Own(R.string.sending), mail.nextTold())
            assertEquals(Words.Own(R.string.message_queued), mail.nextTold())
            session.isOnScreen(false)
        }
    }

    @Test
    fun anAnswerIsGivenOnceAndToldThoughTheReaderWasLeft() = onMain {
        val (asked, goesOn) = CompletableDeferred<Unit>() to CompletableDeferred<Unit>()
        var answers = 0
        val slow = object : MailRepository(place.directory, place.passwords, { KEY }, { it.addSampleMail(50u) }) {
            override suspend fun answerInvitation(message: ULong, answer: InvitationAnswer) {
                answers += 1
                asked.complete(Unit)
                goesOn.await()
                super.answerInvitation(message, answer)
            }
        }
        val reader = slow.readerOf("Sketch of the programme")
        val message = reader.uiState.until { it.newest?.invitation != null }.newest!!
        reader.answerInvitation(message, InvitationAnswer.MAYBE)
        asked.await()
        reader.answerInvitation(message, InvitationAnswer.DECLINED)
        reader.leave()
        goesOn.complete(Unit)
        assertEquals(Words.Own(R.string.sending), slow.nextTold())
        reader.uiState.until { it.answering.isEmpty() }
        assertEquals(1, answers)
        assertEquals(1, slow.sending.value.size)
        assertEquals(InvitationAnswer.MAYBE, slow.openMessage(message.id, false).invitation?.answer)

        // One that can't be given says why, over whichever screen is there.
        val again = slow.readerOf("Sketch of the programme")
        again.uiState.until { it.newest != null }
        again.answerInvitation(message, InvitationAnswer.MAYBE)
        assertEquals(Words.Said("This invitation can't be answered that way now."), slow.nextTold())
    }

    @Test
    fun anEmailLeavesTheListAndItSaysSoThoughTheReaderWasLeft() = onMain {
        FakeMailServer("secret").use { server ->
            server.inbox += "July"
            server.letters[1] = ServedLetter.whole(NEWSLETTER)
            val (mail, session) = inStep(server)
            val reader = mail.readerOf("July")
            val message = reader.uiState.until { it.newest?.unsubscribe != null }.newest!!
            reader.unsubscribe(message)
            reader.leave()
            assertEquals(Words.Own(R.string.unsubscribing), mail.nextTold())
            // The sync says "Sent" as soon as it went out, which may be before.
            val told = setOf(mail.nextTold(), mail.nextTold())
            assertEquals(setOf(Words.Said("The unsubscribe email to leave@list.example is on its way."), Words.Own(R.string.message_sent)), told)
            session.isOnScreen(false)
            assertTrue("leave@list.example" in server.sent.single())
        }
    }
}
