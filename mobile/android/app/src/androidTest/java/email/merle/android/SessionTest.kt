package email.merle.android

import androidx.lifecycle.SavedStateHandle
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.list.MailListViewModel
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionUiState.SignInAgain
import email.merle.android.session.SessionViewModel
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.Servers
import email.merle.core.SyncNews
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeout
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
        val phase = opened(place.open(samples = 20u)).uiState.value.phase
        assertEquals("bea@example.org", (phase as Phase.SignedIn).account.person.email)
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
        assertEquals(Link.InStep, linkAfter(SyncNews.Inbox(5_040u, 5_040u)))
        assertEquals(Link.Waiting(Words.Said("no network")), linkAfter(SyncNews.Waiting("no network")))
        assertEquals(Link.Refused(Words.Said("refused")), linkAfter(SyncNews.Ended("refused", true)))
        assertEquals(Link.Ended(Words.Said("broken")), linkAfter(SyncNews.Ended("broken", false)))
    }

    @Test
    fun aChangeTheServerDidNotTakeIsToldOverTheList() = onMain {
        val mail = place.open(samples = 20u)
        val session = opened(mail)
        val list = MailListViewModel(mail, mail.read { it.accounts().single() }, SavedStateHandle())
        list.uiState.until { it.lines.isNotEmpty() }
        session.hear(SyncNews.Problem("not taken"))
        assertEquals(Words.Said("not taken"), list.uiState.until { it.notice != null }.notice?.words)
    }

    @Test
    fun aProblemWaitsForTheListToTellIt() = onMain {
        val mail = place.open(samples = 20u)
        opened(mail).hear(SyncNews.Problem("not taken"))
        val list = MailListViewModel(mail, mail.read { it.accounts().single() }, SavedStateHandle())
        assertEquals(Words.Said("not taken"), list.uiState.until { it.notice != null }.notice?.words)
    }

    @Test
    fun theSyncRunsWhileTheAppIsOnScreen() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            val servers = Servers("127.0.0.1", server.imapPort.toUShort(), "bea", "127.0.0.1", server.smtpPort.toUShort(), false, "bea")
            mail.signIn("bea@example.org", "secret", servers)
            val session = opened(mail)
            session.isOnScreen(true)
            val link = session.uiState.until { it.link != Link.Connecting && it.link !is Link.GettingMail }.link
            assertEquals(Link.InStep, link)
            assertEquals(listOf(FolderRole.INBOX), mail.read { store -> store.folders().map(Folder::role) })
            assertTrue(server.imapClients > 0)

            session.isOnScreen(false)
            withTimeout(10_000) { while (server.imapClients > 0) delay(50) }
            session.isOnScreen(true)
            withTimeout(10_000) { while (server.imapClients == 0) delay(50) }
            session.isOnScreen(false)
        }
    }

    @Test
    fun aMissingPasswordAsksToSignInAgain() = onMain {
        val session = opened(place.open(samples = 20u))
        assertEquals(Link.Connecting, session.uiState.value.link)
        session.isOnScreen(true)
        val link = session.uiState.until { it.link != Link.Connecting }.link
        val reason = (link as Link.Refused).reason.text(InstrumentationRegistry.getInstrumentation().targetContext.resources)
        assertTrue(reason, reason.contains("bea@example.org"))
    }

    @Test
    fun signingInAgainWithoutAPasswordAsksForIt() = onMain {
        val session = opened(place.open(samples = 20u))
        session.askToSignInAgain()
        session.signInAgain()
        assertEquals(SignInAgain(failure = Words.Own(R.string.enter_password)), session.uiState.value.signInAgain)
    }
}
