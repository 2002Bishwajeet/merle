package email.merle.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionUiState.SignInAgain
import email.merle.android.session.SessionViewModel
import email.merle.core.DraftFields
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.Look
import email.merle.core.Mark
import email.merle.core.RichText
import email.merle.core.SyncNews
import email.merle.core.typedPeople
import kotlinx.coroutines.delay
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class SessionTest {
    @get:Rule val place = TestMail()

    private suspend fun opened(mail: MailRepository) = SessionViewModel(mail).also { session -> session.uiState.until { it.phase != Phase.Opening } }

    @Test
    fun aPhoneWithoutAnAccountIsWelcomed() = onMain {
        assertEquals(Phase.SignedOut, opened(place.open()).uiState.value.phase)
    }

    @Test
    fun aPhoneWithAnAccountOpensItsInbox() = onMain {
        val state = opened(place.open(samples = 20u)).uiState.value
        assertEquals(Phase.SignedIn, state.phase)
        assertEquals("bea@example.org", state.accounts.single().person.email)
    }

    @Test
    fun aStoreThatCannotOpenSaysWhy() = onMain {
        val phase = opened(place.open(key = ByteArray(5))).uiState.value.phase
        assertEquals(Phase.Failed(Words.Said("The key on this phone has 5 bytes instead of 32.")), phase)
    }

    @Test
    fun theLinkFollowsTheSyncsNews() = onMain {
        val session = opened(place.open(samples = 20u))
        fun linkAfter(news: SyncNews) = session.run { hear(news); uiState.value.link }
        assertEquals(Link.GettingMail(200u, 5_040u), linkAfter(SyncNews.Inbox(200u, 5_040u)))
        assertEquals(Link.GettingMail(200u, 5_040u), linkAfter(SyncNews.Changed))
        assertEquals(Link.GettingMail(200u, 5_040u), linkAfter(SyncNews.Problem("not taken")))
        assertEquals(Link.InStep, linkAfter(SyncNews.InStep))
        assertEquals(Link.Waiting(Words.Said("no network")), linkAfter(SyncNews.Waiting("no network")))
        assertEquals(Link.Refused(Words.Said("refused")), linkAfter(SyncNews.Refused("refused")))
        assertEquals(Link.Ended(Words.Said("broken")), linkAfter(SyncNews.Ended("broken")))
    }

    @Test
    fun aChangeTheServerDidNotTakeIsToldOverTheList() = onMain {
        val mail = place.open(samples = 20u)
        val session = opened(mail)
        val list = mail.list()
        list.uiState.until { it.lines.isNotEmpty() }
        session.hear(SyncNews.Problem("not taken"))
        assertEquals(Words.Said("not taken"), list.uiState.until { it.notice != null }.notice?.words)
    }

    @Test
    fun aProblemWaitsForTheListToTellIt() = onMain {
        val mail = place.open(samples = 20u)
        opened(mail).hear(SyncNews.Problem("not taken"))
        val list = mail.list()
        assertEquals(Words.Said("not taken"), list.uiState.until { it.notice != null }.notice?.words)
    }

    @Test
    fun theSyncRunsWhileTheAppIsOnScreen() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            mail.signIn("bea@example.org", "secret", server.servers)
            val session = opened(mail)
            session.isOnScreen(true)
            val link = session.uiState.until { it.link != Link.Connecting && it.link !is Link.GettingMail }.link
            assertEquals(Link.InStep, link)
            assertEquals(listOf(FolderRole.INBOX), mail.read { store -> store.folders().map(Folder::role) })
            assertTrue(server.imapClients > 0)

            session.isOnScreen(false)
            eventually { server.imapClients == 0 }
            session.isOnScreen(true)
            eventually { server.imapClients > 0 }
            session.isOnScreen(false)
        }
    }

    @Test
    fun aMessageGoesOutAndOneThatIsRefusedComesBack() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            val account = mail.signIn("bea@example.org", "secret", server.servers)
            val session = opened(mail)
            session.isOnScreen(true)
            session.uiState.until { it.link == Link.InStep }

            suspend fun send(address: String, text: String): ULong {
                val writing = mail.read { it.write(account) }
                val fields = DraftFields(typedPeople(emptyList(), address, true).people, emptyList(), emptyList(), "Thursday", RichText(text, listOf(Mark(0u, 4u, Look.Bold))))
                mail.read { writing.change(fields) }
                mail.send(writing)
                return mail.read { writing.draft().id }
            }
            send("ada@example.org", "Till Thursday.")
            assertEquals(Words.Own(R.string.sending), mail.nextTold())
            assertEquals(Words.Own(R.string.message_sent), mail.nextTold())
            val arrived = server.sent.single()
            assertTrue(arrived, "Till Thursday." in arrived && "text/plain" in arrived && "<b>Till</b> Thursday." in arrived)
            assertTrue(mail.sending.value.isEmpty())

            val refused = send("refused@example.org", "Is this you?")
            val unsent = mail.unsent.until { it.isNotEmpty() }.single()
            assertEquals(refused, unsent.draft)
            assertTrue(unsent.reason, "nobody here has that address" in unsent.reason)
            assertTrue(mail.sending.value.isEmpty())

            // It goes out after all, without a word to the notice about it.
            val again = mail.read { it.openDraft(refused) }
            val fields = mail.read { again.draft().fields }
            assertEquals("Is this you?", fields.body.text)
            mail.read { again.change(fields.copy(to = typedPeople(emptyList(), "ada@example.org", true).people)) }
            mail.send(again)
            mail.unsent.until { it.isEmpty() }
            assertEquals(2, server.sent.size)
            session.isOnScreen(false)
        }
    }

    @Test
    fun whatIsBeingSentWhenTheAppIsLeftStillGoesOut() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            val account = mail.signIn("bea@example.org", "secret", server.servers)
            val session = opened(mail)
            session.isOnScreen(true)
            session.uiState.until { it.link == Link.InStep }
            val goesOn = server.stalls()
            val writing = mail.read { it.write(account) }
            mail.read { writing.change(DraftFields(typedPeople(emptyList(), "ada@example.org", true).people, emptyList(), emptyList(), "Thursday", RichText("Till then.", emptyList()))) }
            mail.send(writing)
            assertEquals(Words.Own(R.string.sending), mail.nextTold())
            session.isOnScreen(false)
            delay(500)
            // Coming back and leaving again changes nothing either.
            session.isOnScreen(true)
            session.isOnScreen(false)
            delay(500)
            goesOn.countDown()
            assertEquals(Words.Own(R.string.message_sent), mail.nextTold())
            assertEquals(1, server.sent.size)
            eventually { server.imapClients == 0 }
        }
    }

    @Test
    fun aSyncThatCannotReachItsServerEndsWithTheAppLeft() = onMain {
        val server = FakeMailServer("secret")
        val mail = place.open()
        val account = mail.signIn("bea@example.org", "secret", server.servers)
        val session = opened(mail)
        session.isOnScreen(true)
        session.uiState.until { it.link == Link.InStep }
        server.takesNoMail()
        val writing = mail.read { it.write(account) }
        mail.read { writing.change(DraftFields(typedPeople(emptyList(), "ada@example.org", true).people, emptyList(), emptyList(), "Thursday", RichText("Till then.", emptyList()))) }
        mail.send(writing)
        assertEquals(Words.Own(R.string.sending), mail.nextTold())
        session.isOnScreen(false)
        assertEquals(Words.Own(R.string.message_queued), mail.nextTold())
        delay(500)
        assertTrue("it is tried again", server.imapClients > 0)
        session.hear(SyncNews.Waiting("no network"))
        eventually { server.imapClients == 0 }
        server.close()
    }

    @Test
    fun aMissingPasswordAsksToSignInAgain() = onMain {
        val session = opened(place.open(samples = 20u))
        assertEquals(Link.Connecting, session.uiState.value.link)
        session.isOnScreen(true)
        val link = session.uiState.until { it.link != Link.Connecting }.link
        assertEquals(Link.NoPassword(Words.Said("This phone no longer has the password of bea@example.org.")), link)
    }

    @Test
    fun signingInAgainWithoutAPasswordAsksForIt() = onMain {
        val session = opened(place.open(samples = 20u))
        val account = session.uiState.value.accounts.single().id
        session.askToSignInAgain(account)
        session.signInAgain()
        assertEquals(SignInAgain(account, failure = Words.Said("Enter the app password.")), session.uiState.until { it.signInAgain?.isBusy == false }.signInAgain)
    }
}
