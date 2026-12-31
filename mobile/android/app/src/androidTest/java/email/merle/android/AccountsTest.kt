package email.merle.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.list.Destinations
import email.merle.android.list.MailListViewModel
import email.merle.android.list.Place
import email.merle.android.list.chosen
import email.merle.android.list.destinations
import email.merle.android.list.foldersOf
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionViewModel
import email.merle.core.Chosen
import email.merle.core.DraftFields
import email.merle.core.FolderRole
import email.merle.core.ListAction
import email.merle.core.RichText
import email.merle.core.SyncNews
import email.merle.core.typedPeople
import java.time.Instant
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** The samples beside an account of a [FakeMailServer]. */
@RunWith(AndroidJUnit4::class)
class AccountsTest {
    @get:Rule val place = TestMail()

    private fun MailListViewModel.threadsOf(account: ULong): List<Chosen> {
        val folders = uiState.value.folders.filter { it.account == account }.map { it.id }
        return threads.filter { it.folder in folders }
    }

    private suspend fun opened(mail: MailRepository) = SessionViewModel(mail).also { session -> session.uiState.until { it.phase == Phase.SignedIn } }

    @Test
    fun everyInboxIsShownTogetherAndEachAlone() = onMain {
        FakeMailServer("secret").use { server ->
            val list = place.twoAccounts(server).readList()
            val (bea, ada) = list.uiState.value.accounts
            list.uiState.value.run {
                assertTrue(showsAll && isInbox && folder == null)
                assertEquals("new mail is from the first", bea, account)
                assertEquals(accounts, shown)
            }
            assertTrue(list.threadsOf(bea.id).isNotEmpty())
            assertEquals(1, list.threadsOf(ada.id).size)

            list.openInbox(ada.id)
            list.uiState.until { it.isRead }.run {
                assertFalse(showsAll)
                assertEquals(ada, account)
                assertEquals(listOf(ada), shown)
            }
            assertEquals(1, list.threads.size)
            assertEquals(list.threads, list.threadsOf(ada.id))

            list.openInbox(null)
            assertTrue(list.uiState.until { it.isRead }.showsAll)
            list.shows(list.folder(FolderRole.ARCHIVE))
            assertFalse(list.uiState.value.showsAll)
            assertEquals(listOf(bea), list.uiState.value.shown)
        }
    }

    @Test
    fun whatIsDoneWithTheMailOfAllGoesToEachFolderOfItsOwn() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.twoAccounts(server)
            val list = mail.readList()
            val state = list.uiState.value
            val (bea, ada) = state.accounts.map { list.threadsOf(it.id).first() }
            suspend fun unread() = mail.read { store -> listOf(bea, ada).map { store.threads(it.folder, listOf(it.thread)).single().unread } }
            val before = unread()
            assertTrue(before.last())
            val read = list.after { act(ListAction.Read(true), listOf(bea, ada)) }
            assertEquals(listOf(false, false), unread())
            list.undo(checkNotNull(read.change))
            eventually { unread() == before }

            // There is no folder that both could go to, but each Inbox has the tabs.
            assertEquals(Destinations(state.tabs, emptyList()), destinations(state.foldersOf(listOf(bea, ada)), state.folders, state.tabs))
            val folders = destinations(state.foldersOf(listOf(bea)), state.folders, state.tabs).folders
            assertTrue(folders.isNotEmpty() && folders.all { it.account == state.accounts.first().id })

            // The fake server has no Archive yet, so nothing here could bring its mail back.
            val archived = list.after { act(ListAction.Archive, listOf(bea, ada)) }
            assertEquals("2 archived", archived.text)
            assertNull(archived.change)
            assertTrue(bea !in list.threads && ada !in list.threads)
        }
    }

    @Test
    fun whatIsSnoozedIsShownWithTheMailOfItsAccount() = onMain {
        FakeMailServer("secret").use { server ->
            val list = place.twoAccounts(server).readList()
            val (bea, ada) = list.uiState.value.accounts.map { it.id }
            val row = list.threadsOf(bea).first()
            list.after { act(ListAction.Snooze(Instant.now().plusSeconds(3_600)), listOf(row)) }
            list.open(Place.SNOOZED)
            assertEquals(listOf(row), list.uiState.until { it.snoozed.isNotEmpty() }.snoozed.map { it.chosen })
            assertTrue(list.uiState.value.showsAll)
            for ((account, count) in listOf(ada to 0uL, bea to 1uL)) {
                list.openInbox(account)
                assertEquals(count, list.uiState.until { it.isRead }.snoozedCount)
            }
        }
    }

    @Test
    fun anotherAccountIsAddedBesideTheMailAndSyncsByItself() = onMain {
        FakeMailServer("secret").use { server ->
            server.inbox += "Thursday"
            val mail = place.open(samples = 50u)
            val session = opened(mail)
            val list = mail.readList()
            assertFalse("there is one", list.uiState.value.showsAll)
            session.isOnScreen(true)
            val ada = mail.signIn("ada@example.net", "secret", server.servers)
            session.added(ada)
            session.uiState.until { it.link(ada) == Link.InStep }
            val bea = session.uiState.value.accounts.first().id
            assertNotEquals(bea, ada)
            assertTrue("each has a sync of its own", session.uiState.until { it.link(bea) != Link.Connecting }.link(bea) is Link.NoPassword)
            list.openInbox(ada)
            list.uiState.until { list.threads.size == 1 }
            assertEquals(ada, list.uiState.value.account?.id)
            session.isOnScreen(false)
            eventually { server.imapClients == 0 }
        }
    }

    /** What stops one account doesn't keep the mail of the other here. */
    @Test
    fun sendingHasStoppedOnlyOnceNoAccountCanSend() = onMain {
        FakeMailServer("secret").use { server ->
            val session = opened(place.twoAccounts(server))
            val (bea, ada) = session.uiState.value.accounts.map { it.id }
            session.hear(SyncNews.Ended("no"), bea)
            session.uiState.value.run { assertTrue(stopped == null && canSend) }
            session.hear(SyncNews.Ended("broken"), ada)
            session.uiState.value.run { assertTrue(stopped == Words.Said("no") && !canSend) }
            session.hear(SyncNews.Waiting("no network"), ada)
            session.uiState.value.run {
                assertNull("it tries again by itself", stopped)
                assertFalse(canSend)
            }
        }
    }

    @Test
    fun whatOneAccountIsSendingGoesOutThoughTheOtherCannot() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.twoAccounts(server)
            val session = opened(mail)
            val (bea, ada) = session.uiState.value.accounts.map { it.id }
            session.isOnScreen(true)
            session.uiState.until { it.link(ada) == Link.InStep && it.link(bea) is Link.NoPassword }
            val goesOn = server.stalls()
            val writing = mail.read { it.write(ada) }
            mail.read { writing.change(DraftFields(typedPeople(emptyList(), "bea@example.org", true).people, emptyList(), emptyList(), "Thursday", RichText("Till then.", emptyList()))) }
            mail.send(writing)
            assertEquals(Words.Own(R.string.sending), mail.nextTold())
            session.isOnScreen(false)
            // The server is given the message, and the other account's sync ends once more meanwhile.
            session.hear(SyncNews.Ended("broken"), bea)
            assertTrue(server.sent.isEmpty() && server.imapClients > 0)
            goesOn.countDown()
            assertEquals(Words.Own(R.string.message_sent), mail.nextTold())
            assertEquals(1, server.sent.size)
            eventually { server.imapClients == 0 }
        }
    }
}
