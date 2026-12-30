package email.merle.android

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.viewModelScope
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.list.KEPT
import email.merle.android.list.PAGE
import email.merle.android.reader.ReaderViewModel
import email.merle.android.search.Found
import email.merle.android.search.SearchAction
import email.merle.android.search.SearchViewModel
import email.merle.core.FolderRole
import email.merle.core.FoundEmail
import email.merle.core.MailSearch
import email.merle.core.MailStore
import email.merle.core.SearchResults
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** Longer than the typing rests before a server is asked. */
private const val A_WHILE = 1_500L

private const val NO_PASSWORD = "This phone no longer has the password of bea@example.org."

@RunWith(AndroidJUnit4::class)
class SearchTest {
    @get:Rule val place = TestMail()

    private suspend fun MailRepository.searching(role: FolderRole = FolderRole.INBOX, saved: SavedStateHandle = SavedStateHandle()): SearchViewModel {
        val folder = read { store -> store.folders().first { it.role == role }.id }
        return SearchViewModel(this, folder, saved).also { model -> model.uiState.until { it.folder != null } }
    }

    private suspend fun MailRepository.recent() = read(MailStore::recentSearches)

    private fun SearchViewModel.type(text: String) = typed.setTextAndPlaceCursorAtEnd(text)

    private suspend fun SearchViewModel.found(holds: (Found) -> Boolean = { true }): Found = checkNotNull(uiState.until { it.found?.let(holds) == true }.found)

    private suspend fun SearchViewModel.find(text: String): Found {
        type(text)
        return found { it.text == text }
    }

    /** What was found once no server is asked any more. */
    private suspend fun SearchViewModel.askedFor(text: String): Found {
        type(text)
        return found { it.text == text && it.asking.isEmpty() }
    }

    private fun Found.subjects(ids: List<ULong> = here + added) = ids.map { rows[it]?.subject }

    private fun Found.row(position: Int = 0): FoundEmail = rows.getValue((here + added)[position])

    /** With a phone that has the mail [here], and a server that has [later] as well by now. */
    private fun withServer(here: List<String>, later: List<String>, mail: MailRepository = place.open(), test: suspend CoroutineScope.(MailRepository, FakeMailServer) -> Unit) = onMain {
        FakeMailServer("secret").use { server ->
            server.inbox += here
            mail.signedIn(server)
            server.inbox += later
            test(mail, server)
        }
    }

    @Test
    fun whatThePhoneHasIsFoundWhileTyping() = onMain {
        val model = place.open(samples = 20u).searching()
        assertNull(model.uiState.value.found)
        val lisbon = model.find("lisbon")
        assertEquals(6, lisbon.here.size)
        assertTrue(lisbon.subjects().all { it!!.endsWith("Lisbon in March") })
        assertFalse(lisbon.anyWord)
        // Its words are in two emails, of which none has both.
        val either = model.find("lease rehearsal")
        assertTrue(either.anyWord)
        assertEquals(2, either.here.size)
        model.type("")
        model.uiState.until { it.found == null }
    }

    @Test
    fun onlyASearchThatWasMeantIsKept() = onMain {
        val mail = place.open(samples = 20u)
        val model = mail.searching()
        val found = model.find("lisbon")
        delay(500)
        assertEquals(emptyList<String>(), mail.recent())
        model.on(SearchAction.Submit)
        assertEquals(listOf("lisbon"), model.uiState.until { it.recent.isNotEmpty() }.recent)

        // A result that opens.
        val invoice = model.find("invoice")
        assertNotNull(invoice.row().opens)
        assertEquals(listOf("lisbon"), mail.recent())
        model.on(SearchAction.Open(invoice.row()))
        eventually { mail.recent() == listOf("invoice", "lisbon") }

        // Search pressed before what was typed is searched for, and then something else typed.
        model.type("berths")
        model.on(SearchAction.Submit)
        assertTrue(model.uiState.value.found?.text == "invoice")
        eventually { mail.recent().first() == "berths" }
        model.type("ferr")
        model.on(SearchAction.Submit)
        model.type("ferry")
        model.found { it.text == "ferry" }
        delay(500)
        assertEquals(listOf("berths", "invoice", "lisbon"), mail.recent())
        assertEquals(6, found.here.size)
    }

    @Test
    fun aRecentSearchRunsAgainAndOneOrAllAreForgotten() = onMain {
        val mail = place.open(samples = 20u)
        val model = mail.searching()
        for (text in listOf("one", "two", "lisbon", "four", "five", "six")) {
            model.type(text)
            model.on(SearchAction.Submit)
            model.uiState.until { it.recent.firstOrNull() == text }
        }
        assertEquals(listOf("six", "five", "four", "lisbon", "two"), model.uiState.value.recent)
        model.type("")
        model.uiState.until { it.found == null }

        model.on(SearchAction.Repeat("lisbon"))
        assertEquals("lisbon", model.typed.text.toString())
        assertEquals(6, model.found { it.text == "lisbon" }.here.size)
        assertEquals(listOf("lisbon", "six", "five", "four", "two"), model.uiState.until { it.recent.first() == "lisbon" }.recent)
        model.on(SearchAction.Forget("five"))
        model.uiState.until { it.recent == listOf("lisbon", "six", "four", "two") }
        assertEquals(listOf("lisbon", "six", "four", "two"), mail.recent())
        model.on(SearchAction.ForgetAll)
        model.uiState.until { it.recent.isEmpty() }
        assertTrue(mail.recent().isEmpty())
    }

    @Test
    fun anOldSearchThatAnswersLateNeverReplacesANewerOne() = onMain {
        val late = CompletableDeferred<Unit>()
        val slow = object : MailRepository(place.directory, place.passwords, { KEY }, { it.addSampleMail(20u) }) {
            var answered = 0

            override suspend fun search(text: String, folder: ULong?, use: suspend CoroutineScope.(MailSearch) -> Unit): Boolean {
                if (text !in listOf("lisbon", "\"\"")) return super.search(text, folder, use)
                withContext(NonCancellable) { late.await() }
                try {
                    return super.search(text, folder, use)
                } finally {
                    answered++
                }
            }
        }
        val model = slow.searching()
        // The last has nothing that can be searched for.
        for (old in listOf("lisbon", "\"\"")) {
            model.type(old)
            delay(500)
        }
        model.find("invoice")
        late.complete(Unit)
        eventually { slow.answered == 2 }
        delay(500)
        assertEquals("invoice", model.uiState.value.found?.text)
        assertEquals(listOf("Invoice 218"), model.found().subjects())
    }

    @Test
    fun whatAServerAddsComesBelowAndNoRowMoves() = withServer(listOf("Invoice 1", "The ferry", "Invoice 2"), List(60) { "Invoice ${it + 3}" }) { mail, server ->
        val stall = server.searchesStall()
        val model = mail.searching()
        val before = model.find("invoice")
        assertEquals(setOf("Invoice 1", "Invoice 2"), before.subjects().toSet())
        eventually { server.searched.size == 1 }
        // The store is read while the server takes its time.
        assertEquals(3uL, mail.read { store -> store.folders().single { it.role == FolderRole.INBOX }.unread })
        stall.countDown()

        val after = model.found { it.asking.isEmpty() }
        assertEquals(before.here, after.here)
        assertEquals(before.here, (after.here + after.added).take(2))
        assertEquals(before.subjects(), after.subjects(after.here))
        assertEquals(before.rows, after.rows.filterKeys(before.rows::contains))
        assertTrue("${after.added.size}", after.added.size in 23..25)
        // It is asked once, until the end of the list is near.
        delay(A_WHILE)
        assertEquals(after.added, model.found().added)

        model.on(SearchAction.AskMore)
        model.on(SearchAction.AskMore)
        val more = model.found { it.asking.isEmpty() && it.added.size > after.added.size }
        assertEquals(after.added, more.added.take(after.added.size))
        model.on(SearchAction.AskMore)
        val all = model.found { it.asking.isEmpty() && it.unfinished.isEmpty() }
        assertEquals(before.here, all.here)
        assertEquals(60, all.added.size)
        assertFalse(all.isNothing)
        // Each time it went on where it was.
        assertEquals(1, server.searched.size)
    }

    @Test
    fun aServerIsNotAskedWhileTyping() {
        val asked = AtomicInteger()
        val mail = object : MailRepository(place.directory, place.passwords, { KEY }) {
            override suspend fun askServer(search: MailSearch, account: ULong): SearchResults {
                asked.incrementAndGet()
                return super.askServer(search, account)
            }
        }
        withServer(listOf("The ferry"), emptyList(), mail) { _, _ ->
            val model = mail.searching()
            for (text in listOf("fe", "fer", "ferr", "ferry")) model.find(text)
            assertEquals(0, asked.get())
            model.found { it.asking.isEmpty() }
            assertEquals(1, asked.get())
        }
    }

    @Test
    fun anotherSearchEndsWhatTheServerIsAskedForTheOldOne() {
        val ended = AtomicInteger()
        val mail = object : MailRepository(place.directory, place.passwords, { KEY }) {
            override suspend fun askServer(search: MailSearch, account: ULong) = try {
                super.askServer(search, account)
            } finally {
                ended.incrementAndGet()
            }
        }
        withServer(listOf("Invoice 1", "The ferry"), listOf("Invoice 2"), mail) { _, server ->
            val stall = server.searchesStall()
            val model = mail.searching()
            model.find("invoice")
            eventually { server.searched.size == 1 }
            // Once nothing is searched for, once something else is, and once the screen is left.
            model.type("")
            eventually { ended.get() == 1 }
            model.find("invoice")
            eventually { server.searched.size == 2 }
            assertEquals(1, ended.get())
            model.type("ferry")
            eventually { ended.get() == 2 && server.searched.size == 3 }
            val ferry = model.found { it.text == "ferry" }
            assertEquals(1, ferry.asking.size)
            assertEquals(listOf("The ferry"), ferry.subjects())
            model.viewModelScope.cancel()
            eventually { ended.get() == 3 }
            stall.countDown()
        }
    }

    @Test
    fun aLeftSearchLetsGoOfTheServerAndIsClosedOnlyAfterItsLastCall() = onMain {
        val (asked, ends) = CompletableDeferred<MailSearch>() to CompletableDeferred<Unit>()
        val slow = object : MailRepository(place.directory, place.passwords, { KEY }, { it.addSampleMail(20u) }) {
            var wasThere: Result<SearchResults>? = null

            override suspend fun askServer(search: MailSearch, account: ULong): SearchResults = withContext(NonCancellable) {
                asked.complete(search)
                ends.await()
                runCatching(search::results).also { wasThere = it }.getOrThrow()
            }
        }
        val model = slow.searching()
        model.find("lisbon")
        val search = asked.await()
        model.viewModelScope.cancel()
        delay(500)
        ends.complete(Unit)
        eventually { slow.wasThere != null }
        assertEquals(6, slow.wasThere!!.getOrThrow().ids.size)
        eventually { runCatching(search::results).isFailure }
    }

    @Test
    fun aServerThatCannotBeAskedSaysWhyAndKeepsWhatWasFound() = withServer(listOf("Invoice 1"), listOf("Invoice 2")) { mail, server ->
        val account = mail.read { it.accounts().single().id }
        place.passwords.removeAll()
        val model = mail.searching()
        val refused = model.askedFor("invoice")
        assertEquals(mapOf(account to Words.Said(NO_PASSWORD)), refused.refusals)
        assertEquals(listOf("Invoice 1"), refused.subjects())
        // It isn't asked again by itself, however near the end is.
        model.on(SearchAction.AskMore)
        assertEquals(refused, model.uiState.value.found)
        // One that found nothing on the phone hasn't found nothing at all.
        assertFalse(model.askedFor("zeppelin").isNothing)
        assertNull(withTimeoutOrNull(200) { mail.told.first() })

        val again = model.askedFor("invoice")
        assertEquals(1, again.refusals.size)
        place.passwords.save(account, "secret")
        model.on(SearchAction.AskAgain)
        assertTrue(model.found().refusals.isEmpty())
        val asked = model.found { it.asking.isEmpty() }
        assertTrue(asked.refusals.isEmpty())
        assertEquals(1, asked.added.size)
        assertEquals(1, server.searched.size)
    }

    @Test
    fun anEmailOnlyTheServerHasOpensOnceItIsHere() = withServer(listOf("Invoice 1"), listOf("Invoice 2")) { mail, _ ->
        val model = mail.searching()
        model.askedFor("invoice")
        val added = model.found { it.added.isNotEmpty() }.added.single()
        model.on(SearchAction.Show(1))
        val row = model.found { added in it.rows }.rows.getValue(added)
        assertNull(row.opens)
        assertEquals("Invoice 2", row.subject)
        model.on(SearchAction.Open(row))
        assertEquals(Words.Own(R.string.opens_later), mail.nextTold())
        delay(300)
        assertTrue(mail.recent().isEmpty())

        syncUntil(mail) { model.found().rows[added]?.opens != null }
        val here = model.found()
        assertEquals(listOf(added), here.added)
        val opens = here.rows.getValue(added).opens!!
        val reader = ReaderViewModel(mail, here.rows.getValue(added).folder, opens.thread, opens.message)
        assertTrue(opens.message in reader.uiState.until { it.conversation != null }.opened)
    }

    @Test
    fun nothingIsFoundOnlyOnceTheServerHasNothingEither() = withServer(listOf("Invoice 1"), emptyList()) { mail, server ->
        val stall = server.searchesStall()
        val model = mail.searching()
        assertFalse(model.find("zeppelin").isNothing)
        eventually { server.searched.size == 1 }
        assertFalse(model.found().isNothing)
        stall.countDown()
        model.found { it.asking.isEmpty() }
        assertTrue(model.found().isNothing)
    }

    @Test
    fun nothingIsFoundAnyMoreOnceAllOfItLeftTheFolder() {
        val found = Found("invoice", false, listOf(1uL), 1, false, emptyList(), emptySet())
        assertFalse(found.isNothing)
        assertTrue(found.with(listOf(1uL), emptyList()).isNothing)
    }

    @Test
    fun oneFolderIsSearchedAloneUntilEveryFolderIsChosen() = onMain {
        val mail = place.open(samples = 20u)
        val model = mail.searching(FolderRole.SENT)
        assertTrue(model.uiState.value.isEverywhere)
        assertEquals(6, model.find("lisbon").here.size)
        model.on(SearchAction.Choose(isEverywhere = false))
        val sent = model.found { !it.isEverywhere }
        assertEquals("lisbon", sent.text)
        assertEquals(2, sent.here.size)
        assertTrue(sent.rows.values.all { it.folder == model.uiState.value.folder?.id })
        assertTrue(model.find("berths").here.isEmpty())
        model.on(SearchAction.Choose(isEverywhere = true))
        assertEquals(1, model.found { it.isEverywhere }.here.size)
    }

    @Test
    fun rowsFarFromTheScreenAreLetGo() = onMain {
        val model = place.open(samples = 3_000u).searching()
        val found = model.find("saturday")
        assertTrue("${found.here.size}", found.here.size > 400)
        assertEquals(PAGE, found.rows.size)
        var held = 0
        for (position in 0..400 step PAGE) {
            model.on(SearchAction.Show(position))
            val rows = model.found { now -> now.pageAt(position).all(now.rows::contains) }.rows
            held = maxOf(held, rows.size)
        }
        assertTrue("$held", held in 151..2 * KEPT)
        val end = model.found()
        assertFalse(end.here.first() in end.rows)
        model.on(SearchAction.Show(0))
        assertEquals(found.rows, model.found { it.here.first() in it.rows }.rows.filterKeys(found.rows::contains))
    }

    @Test
    fun rowsFollowTheMail() = onMain {
        val mail = place.open(samples = 20u)
        val model = mail.searching()
        model.type("rehearsal")
        model.on(SearchAction.Choose(isEverywhere = false))
        val row = model.found { !it.isEverywhere }.row()
        assertFalse(row.starred)
        val thread = row.opens!!.thread
        mail.change { it.setStarred(row.folder, thread, true) }
        model.found { it.rows[row.id]?.starred == true }
        val archived = mail.change { it.archive(row.folder, thread) }
        val without = model.found { row.id !in it.here }
        assertTrue(without.here.isEmpty())
        mail.change { it.undo(archived) }
        assertEquals(listOf(row.id), model.found { it.here.isNotEmpty() && it.rows.isNotEmpty() }.here)
    }

    @Test
    fun whatWasTypedIsThereWhenAndroidEndedTheApp() = onMain {
        val mail = place.open(samples = 20u)
        val saved = SavedStateHandle()
        val first = mail.searching(FolderRole.SENT, saved)
        first.on(SearchAction.Choose(isEverywhere = false))
        first.find("lisbon")
        first.viewModelScope.cancel()
        val again = mail.searching(FolderRole.SENT, SavedStateHandle(saved.keys().associateWith { saved.get<Any>(it) }))
        assertEquals("lisbon", again.typed.text.toString())
        val found = again.found()
        assertEquals("lisbon", found.text)
        assertFalse(found.isEverywhere)
        assertEquals(2, found.here.size)
    }

    @Test
    fun aResultOpensItsConversationAtThatEmail() = onMain {
        val mail = place.open(samples = 20u)
        val row = mail.searching().find("choir").row()
        val opens = row.opens!!
        val state = ReaderViewModel(mail, row.folder, opens.thread, opens.message).uiState.until { it.conversation != null }
        val messages = state.conversation!!.messages.map { it.id }
        assertEquals(6, messages.size)
        assertEquals(messages.first(), opens.message)
        // The newest is open below it, as it always is.
        assertEquals(setOf(messages.first(), messages.last()), state.opened.keys)
    }
}
