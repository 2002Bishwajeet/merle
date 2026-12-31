package email.merle.android

import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.tabs.PRIMARY
import email.merle.android.tabs.RuleKind
import email.merle.android.tabs.TabViewModel
import email.merle.android.tabs.TabsViewModel
import email.merle.core.MailException
import email.merle.core.MailRule
import email.merle.core.MailStore
import email.merle.core.TabSettings
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.yield
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

private val NORA = MailRule.From("nora@example.org", "Nora Lindqvist")

/** The Inbox's tabs, and the rules of one of the user's own. */
@RunWith(AndroidJUnit4::class)
class TabsTest {
    @get:Rule val place = TestMail()

    private val TabsViewModel.names get() = uiState.value.tabs.map(TabSettings::name)

    private suspend fun MailRepository.tabs() = TabsViewModel(this).also { tabs -> tabs.uiState.until { it.tabs.isNotEmpty() } }

    private suspend fun MailRepository.kept() = read { it.tabSettings() }

    private suspend fun MailRepository.kept(tab: String) = kept().first { it.id == tab }

    /** A tab of the user's own, called Choir, that takes nothing yet. */
    private suspend fun MailRepository.choir() = TabViewModel(this, change { it.addTab("Choir") }).also { tab -> tab.uiState.until { it.belonging == 0uL } }

    private fun TabViewModel.type(kind: RuleKind, words: String) = typed.getValue(kind).setTextAndPlaceCursorAtEnd(words)

    private suspend fun TabViewModel.keep(kind: RuleKind, words: String) {
        val count = uiState.value.settings?.rules.orEmpty().size
        type(kind, words)
        add(kind)
        uiState.until { it.settings?.rules?.size == count + 1 }
    }

    @Test
    fun theyAreMovedButNeverAbovePrimary() = onMain {
        val mail = place.open(samples = 50u)
        val list = mail.readList()
        val tabs = mail.tabs()
        assertEquals(listOf("Primary", "Updates", "Promotions", "Social", "Forums"), tabs.names)
        val (updates, forums) = tabs.uiState.value.tabs.run { this[1].id to this[4].id }
        fun placed(name: String, place: Int) = Words.Own(R.string.place_of, listOf(name, "$place", "5").map(Words::Said))

        tabs.move(forums, 3)
        assertEquals(placed("Forums", 4), tabs.moved.first())
        assertEquals(listOf("Primary", "Updates", "Promotions", "Forums", "Social"), mail.kept().map { it.name })
        val inStrip = mail.kept().filterNot { it.hidden }.map { it.name }
        list.uiState.until { state -> state.tabs.map { it.name } == inStrip }

        // Neither goes anywhere, so there is nothing to say of them.
        tabs.move(updates, 0)
        tabs.move(PRIMARY, 3)
        tabs.move(updates, 9)
        assertEquals(placed("Updates", 5), tabs.moved.first())
        assertEquals(listOf("Primary", "Promotions", "Forums", "Social", "Updates"), mail.kept().map { it.name })
        tabs.uiState.until { tabs.names == listOf("Primary", "Promotions", "Forums", "Social", "Updates") }

        tabs.uiState.value.run {
            val second = this.tabs[1].id
            assertTrue(canMove(second, 1) && canMove(updates, -1))
            assertFalse(canMove(PRIMARY, 1) || canMove(second, -1) || canMove(updates, 1))
        }
    }

    @Test
    fun aMoveThatFailsIsNotSaidToBeDone() = onMain {
        val mail = place.open(samples = 50u)
        val tabs = mail.tabs()
        val id = tabs.add("Choir")
        tabs.uiState.until { it.placeOf(id) == 1 }
        val said = mutableListOf<Words>()
        val listening = launch { tabs.moved.collect(said::add) }
        mail.read { it.deleteTab(id) }
        tabs.move(id, 2)
        assertEquals(Words.Said("That tab was deleted."), mail.nextTold())
        tabs.uiState.until { it.placeOf(id) < 0 }
        assertEquals(emptyList<Words>(), said)
        listening.cancel()
    }

    /** A store of which one read can be told late. */
    private inner class Slow : MailRepository(place.directory, place.passwords, { KEY }, { it.addSampleMail(50u) }) {
        private var before = -1
        private val isRead = CompletableDeferred<Unit>()
        private val goesOn = CompletableDeferred<Unit>()

        /** Changes mail. The read that follows tells what it found only once [goOn] is called. */
        suspend fun changeAndHold(change: (MailStore) -> Unit) {
            before = 1
            this.change(change)
            isRead.await()
        }

        /** Lets it be told, after the newer reads if those don't wait for it. */
        suspend fun goOn() {
            delay(500)
            goesOn.complete(Unit)
            // Whoever waits for it has its turn.
            repeat(20) { yield() }
        }

        override suspend fun <T> read(work: (MailStore) -> T): T {
            if (before < 0) return super.read(work)
            val isHeld = before == 0
            before--
            return super.read(work).also {
                if (isHeld) {
                    isRead.complete(Unit)
                    goesOn.await()
                }
            }
        }
    }

    @Test
    fun anOlderReadOfARuleTakesNoneAway() = onMain {
        val mail = Slow()
        val (score, rehearsal, concert) = listOf("score", "rehearsal", "concert").map(MailRule::Subject)
        val id = mail.change { store -> store.addTab("Choir").also { store.setTabRules(it, listOf(score)) } }
        val tab = TabViewModel(mail, id)
        tab.uiState.until { it.belonging != null }
        mail.changeAndHold { it.renameTab(id, "Chorus") }
        tab.type(RuleKind.SUBJECT, "rehearsal")
        tab.add(RuleKind.SUBJECT)
        eventually { mail.kept(id).rules == listOf(score, rehearsal) }
        mail.goOn()
        tab.uiState.until { it.settings?.rules == listOf(score, rehearsal) }
        tab.type(RuleKind.SUBJECT, "concert")
        tab.add(RuleKind.SUBJECT)
        tab.uiState.until { it.settings?.rules?.contains(concert) == true }
        assertEquals(listOf(score, rehearsal, concert), mail.kept(id).rules)
    }

    /** The page can be behind what was changed elsewhere. */
    @Test
    fun anEditGoesByTheRulesThatAreKept() = onMain {
        val mail = Slow()
        val tab = mail.choir()
        val (score, rehearsal) = listOf("score", "rehearsal").map(MailRule::Subject)
        mail.changeAndHold { it.renameTab(tab.tab, "Chorus") }
        mail.change { it.setTabRules(tab.tab, listOf(score)) }
        assertEquals(emptyList<MailRule>(), tab.uiState.value.settings?.rules)
        tab.type(RuleKind.SUBJECT, "rehearsal")
        tab.add(RuleKind.SUBJECT)
        eventually { mail.kept(tab.tab).rules == listOf(score, rehearsal) }
        mail.goOn()
        tab.uiState.until { it.settings?.rules == listOf(score, rehearsal) }
    }

    @Test
    fun anOlderReadMovesNoTabBack() = onMain {
        val mail = Slow()
        val tabs = mail.tabs()
        val forums = tabs.uiState.value.tabs.last().id
        mail.changeAndHold { it.setTabLearns(forums, false) }
        tabs.move(forums, 1)
        tabs.moved.first()
        mail.goOn()
        tabs.uiState.until { it.placeOf(forums) == 1 && !it.tabs[1].learns }
    }

    @Test
    fun aHiddenTabLeavesTheStripAndComesBack() = onMain {
        val mail = place.open(samples = 50u)
        val list = mail.readList()
        val tabs = mail.tabs()
        val updates = tabs.uiState.value.tabs[1]
        val primary = tabs.uiState.value.tabs[0].conversations
        tabs.hide(updates, true)
        list.uiState.until { state -> state.tabs.none { it.id == updates.id } }
        tabs.uiState.until { it.tabs[1].hidden && it.tabs[0].conversations > primary }
        tabs.hide(updates, false)
        list.uiState.until { state -> state.tabs.any { it.id == updates.id } }
        tabs.uiState.until { !it.tabs[1].hidden && it.tabs[0].conversations == primary }
    }

    @Test
    fun aNewTabIsRightUnderPrimaryAndItsNameIsItsOwn() = onMain {
        val mail = place.open(samples = 50u)
        val list = mail.readList()
        val tabs = mail.tabs()
        val id = tabs.add("Choir")
        assertEquals(1, tabs.uiState.until { it.tabs.size == 6 }.placeOf(id))
        list.uiState.until { it.tabs.getOrNull(1)?.name == "Choir" }
        assertEquals("There is a tab called Updates already.", runCatching { tabs.add("Updates") }.exceptionOrNull()?.message)
        val tab = TabViewModel(mail, id)
        tab.rename("Chorus")
        tab.uiState.until { it.settings?.name == "Chorus" }
        list.uiState.until { it.tabs[1].name == "Chorus" }
        assertTrue(runCatching { tab.rename(" ") }.exceptionOrNull() is MailException)
        assertEquals("Chorus", mail.kept(id).name)
    }

    @Test
    fun theCountFollowsWhatIsTypedAndKept() = onMain {
        val mail = place.open(samples = 50u)
        val tab = mail.choir()
        tab.type(RuleKind.FROM, "nora@example.org")
        tab.uiState.until { it.belonging == 1uL }
        assertEquals("it is only typed", emptyList<MailRule>(), mail.kept(tab.tab).rules)
        tab.add(RuleKind.FROM)
        assertEquals(listOf(NORA), tab.uiState.until { it.settings?.rules?.isNotEmpty() == true }.settings?.rules)
        assertEquals("Nora Lindqvist", tab.uiState.value.people[NORA]?.name)
        eventually { tab.typed.getValue(RuleKind.FROM).text.isEmpty() }
        tab.type(RuleKind.SUBJECT, "invoice")
        tab.uiState.until { it.belonging == 2uL }
        tab.typed.getValue(RuleKind.SUBJECT).clearText()
        tab.uiState.until { it.belonging == 1uL }
        tab.remove(NORA)
        tab.uiState.until { it.belonging == 0uL && it.settings?.rules?.isEmpty() == true }
    }

    @Test
    fun anOlderCountNeverShowsOnceMoreIsTyped() = onMain {
        val slow = listOf(MailRule.From("example.org", null))
        val isAsked = CompletableDeferred<Unit>()
        val goesOn = CompletableDeferred<Unit>()
        val asked = mutableListOf<List<MailRule>>()
        val mail = object : MailRepository(place.directory, place.passwords, { KEY }, { it.addSampleMail(50u) }) {
            override suspend fun wouldHold(tab: String, rules: List<MailRule>): ULong {
                asked += rules
                if (rules != slow) return super.wouldHold(tab, rules)
                return read { store ->
                    isAsked.complete(Unit)
                    runBlocking { goesOn.await() }
                    store.tabWouldHold(tab, rules)
                }
            }
        }
        val tab = mail.choir()
        val shown = mutableListOf<ULong?>()
        val listening = launch { tab.uiState.map { it.belonging }.distinctUntilChanged().collect(shown::add) }
        for (length in 1.."example.org".length) {
            tab.type(RuleKind.FROM, "example.org".take(length))
            // What hears of it has its turn.
            repeat(10) { yield() }
        }
        isAsked.await()
        assertTrue("it is asked when the typing rests, not for every letter: ${asked.size}", asked.size < 6)
        tab.type(RuleKind.FROM, "nora@example.org")
        goesOn.complete(Unit)
        tab.uiState.until { it.belonging == 1uL }
        assertEquals(listOf<ULong?>(0uL, 1uL), shown)
        listening.cancel()
    }

    @Test
    fun aRuleThatCanFindNothingStaysToBeCorrected() = onMain {
        val tab = place.open(samples = 50u).choir()
        tab.type(RuleKind.SUBJECT, "?!")
        tab.add(RuleKind.SUBJECT)
        assertEquals(mapOf(RuleKind.SUBJECT to Words.Said("No message can be found by \"?!\".")), tab.uiState.until { it.refusals.isNotEmpty() }.refusals)
        assertEquals("?!", tab.typed.getValue(RuleKind.SUBJECT).text.toString())
        tab.type(RuleKind.SUBJECT, "score")
        tab.uiState.until { it.refusals.isEmpty() }
    }

    /** As when the cross of a rule is tapped with another still typed. */
    @Test
    fun whatIsTypedIsKeptBesideARemoval() = onMain {
        val mail = place.open(samples = 50u)
        val tab = mail.choir()
        tab.keep(RuleKind.SUBJECT, "score")
        tab.type(RuleKind.SUBJECT, "rehearsal")
        tab.add(RuleKind.SUBJECT)
        tab.remove(MailRule.Subject("score"))
        tab.uiState.until { it.settings?.rules == listOf(MailRule.Subject("rehearsal")) }
        assertEquals(listOf(MailRule.Subject("rehearsal")), mail.kept(tab.tab).rules)
    }

    @Test
    fun whatIsTypedIsKeptWhenTheTabIsLeftOrItsRefusalIsTold() = onMain {
        val mail = place.open(samples = 50u)
        val tab = mail.choir()
        tab.type(RuleKind.SUBJECT, "rehearsal")
        tab.type(RuleKind.LIST, "choeur.example.org")
        tab.leave()
        eventually { mail.kept(tab.tab).rules == listOf(MailRule.Subject("rehearsal"), MailRule.List("choeur.example.org")) }
        tab.type(RuleKind.SUBJECT, "?!")
        tab.leave()
        assertEquals(Words.Said("No message can be found by \"?!\"."), mail.nextTold())
    }

    @Test
    fun learningIsKept() = onMain {
        val mail = place.open(samples = 50u)
        val tab = mail.choir()
        assertEquals(true, tab.uiState.value.settings?.learns)
        tab.learn(false)
        assertEquals(false, tab.uiState.value.settings?.learns)
        eventually { !mail.kept(tab.tab).learns }
    }

    @Test
    fun aDeletedTabComesBackWithItsRules() = onMain {
        val mail = place.open(samples = 50u)
        val list = mail.readList()
        val tab = mail.choir()
        tab.keep(RuleKind.LIST, "choeur.example.org")
        val notice = list.after { deleteTab(tab.tab, "Choir") }
        assertEquals("“Choir” deleted", notice.text)
        list.uiState.until { state -> state.tabs.none { it.id == tab.tab } }
        list.undo(checkNotNull(notice.change))
        list.uiState.until { state -> state.tabs.any { it.id == tab.tab } }
        assertEquals(listOf(MailRule.List("choeur.example.org")), mail.kept(tab.tab).rules)
    }
}
