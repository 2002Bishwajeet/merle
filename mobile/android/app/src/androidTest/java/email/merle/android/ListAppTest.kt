package email.merle.android

import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsNotSelected
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasScrollToNodeAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isDialog
import androidx.compose.ui.test.isHeading
import androidx.compose.ui.test.isPopup
import androidx.compose.ui.test.isSelectable
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeLeft
import androidx.compose.ui.test.swipeRight
import androidx.compose.ui.test.swipeUp
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.data.Notice
import email.merle.android.data.Words
import email.merle.android.design.MerleTheme
import email.merle.android.list.MailListAction
import email.merle.android.list.MailListContent
import email.merle.android.list.MailListUiState
import email.merle.android.list.RowAction
import email.merle.android.list.Swipes
import email.merle.android.list.setSwipes
import email.merle.android.list.threads
import email.merle.android.session.Link
import email.merle.android.tabs.RuleKind
import email.merle.android.tabs.TabContent
import email.merle.android.tabs.TabUiState
import email.merle.core.MailAccount
import email.merle.core.MailRule
import email.merle.core.Person
import java.time.Instant
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

private const val MINUTES = "Minutes from Thursday"
private const val LISBON = "Lisbon in March"

/** Selecting, swiping, what waits for its time, and whose mail it is, as people use them. */
@OptIn(ExperimentalTestApi::class)
@RunWith(AndroidJUnit4::class)
class ListAppTest {
    private val place = TestMail()
    private val app = createAndroidComposeRule<ComponentActivity>()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    private fun row(name: String) = hasContentDescription(name, substring = true)

    private fun title(name: String) = hasText(name) and isHeading()

    private fun gone(name: String) = app.waitUntilDoesNotExist(row(name), SLOW)

    private fun tap(name: String) = app.onNodeWithContentDescription(name).performClick()

    private fun pressBack() = app.runOnUiThread { app.activity.onBackPressedDispatcher.onBackPressed() }

    /** Picks [name] in the menu or the sheet that is open. */
    private fun choose(name: String, isWhole: Boolean = true) {
        val its = hasText(name, substring = !isWhole) and (hasAnyAncestor(isPopup()) or hasAnyAncestor(isDialog()))
        app.waitFor(its)
        app.onNode(its).performClick()
    }

    /** One of those beside the list. */
    private fun mailbox(name: String) = hasText(name) and isSelectable()

    private fun openMailbox(name: String) {
        tap("Mailboxes")
        app.waitFor(mailbox(name))
        app.onNode(mailbox(name)).performScrollTo().performClick()
        app.waitFor(title(name))
    }

    private fun select(vararg names: String) {
        app.waitFor(row(names.first()))
        app.onNode(row(names.first())).performTouchInput { longClick() }
        app.waitFor(title("1 selected"))
        for (name in names.drop(1)) app.onNode(row(name)).performClick()
        app.waitFor(title("${names.size} selected"))
    }

    private fun spokenActions(name: String) = app.onNode(row(name)).fetchSemanticsNode().config.getOrNull(SemanticsActions.CustomActions).orEmpty()

    /** Does what TalkBack offers of the row [name]. */
    private fun perform(action: String, name: String) {
        val its = spokenActions(name).first { it.label == action }
        app.runOnUiThread { its.action() }
    }

    private fun open(mail: MailRepository = place.open(samples = 200u)) = mail.also { app.setContent { MerleTheme { MerleApp(it) } } }

    @Test
    fun heldRowsAreArchivedTogetherAndUndoBringsThemBack() {
        open()
        select(MINUTES, LISBON)
        app.onNode(row(MINUTES)).assertIsSelected()
        app.onNode(row("Inès")).assertIsNotSelected()
        app.onNodeWithContentDescription("Compose").assertDoesNotExist()
        app.onNodeWithText("Search mail").assertDoesNotExist()
        tap("Archive")
        app.waitFor(hasText("2 archived"))
        gone(MINUTES)
        gone(LISBON)
        app.waitFor(hasContentDescription("Compose"))
        app.onNodeWithText("Undo").performClick()
        app.waitFor(row(MINUTES))
        app.waitFor(row(LISBON))
    }

    @Test
    fun selectingEndsWithItsLastRowWithBackAndByItsButton() {
        open()
        select(MINUTES)
        app.onNode(row(MINUTES)).performClick()
        app.waitFor(hasText("Search mail"))
        select(MINUTES)
        pressBack()
        app.waitFor(hasText("Search mail"))
        assertTrue("Back leaves selecting, not the app", !app.activity.isFinishing)
        select(MINUTES)
        tap("Select all")
        app.waitUntilDoesNotExist(title("1 selected"), SLOW)
        app.onNode(row("Inès")).assertIsSelected()
        tap("Stop selecting")
        app.waitFor(hasText("Search mail"))
        // A tap opens again.
        app.onNode(row(MINUTES)).performClick()
        app.waitFor(hasContentDescription("Back", substring = true))
    }

    @Test
    fun selectedRowsAreSnoozedMovedAndStarred() {
        open()
        select(MINUTES, LISBON)
        tap("Snooze")
        choose("Tomorrow")
        app.waitFor(hasText("2 snoozed until", substring = true))
        app.onNodeWithText("Undo").performClick()

        app.waitFor(row(LISBON))
        select(MINUTES, LISBON)
        tap("Move")
        app.waitFor(title("Folders"))
        val here = hasText("Primary") and hasText("Here")
        app.onNode(here).assertIsNotEnabled()
        choose("Promotions")
        app.waitFor(hasText("2 moved to Promotions"))
        gone(MINUTES)
        app.onNodeWithText("Undo").performClick()

        app.waitFor(row(LISBON))
        select(MINUTES, LISBON)
        tap("More")
        choose("Star")
        app.waitFor(hasText("2 starred"))
        app.waitFor(hasContentDescription("Starred", substring = true) and row(MINUTES))

        select(MINUTES)
        tap("Mark unread")
        app.waitFor(hasText("Marked as unread"))
        app.waitFor(hasContentDescription("Unread, ", substring = true) and row(MINUTES))
    }

    @Test
    fun talkBackHasEveryActionOfARow() {
        open()
        app.waitFor(row(MINUTES))
        assertEquals(listOf("Select", "Archive", "Delete", "Snooze", "Move", "Mark unread", "Star"), spokenActions(MINUTES).map { it.label })
        perform("Star", MINUTES)
        app.waitFor(hasText("Starred"))
        app.waitUntil(SLOW) { spokenActions(MINUTES).any { it.label == "Remove star" } }
        perform("Delete", MINUTES)
        app.waitFor(hasText("Moved to Trash"))
        gone(MINUTES)
        perform("Select", LISBON)
        app.waitFor(title("1 selected"))
        assertTrue("a tap is all there is while selecting", spokenActions(LISBON).isEmpty())
    }

    @Test
    fun swipesDoWhatWasChosen() {
        val mail = place.open(samples = 200u)
        runBlocking { mail.setSwipes(Swipes(RowAction.STAR, RowAction.SNOOZE)) }
        open(mail)
        app.waitFor(row(MINUTES))
        app.onNode(row(MINUTES)).performTouchInput { swipeRight() }
        app.waitFor(hasText("Starred"))
        app.waitFor(hasContentDescription("Starred", substring = true) and row(MINUTES))
        app.onNode(row(MINUTES)).performTouchInput { swipeLeft() }
        choose("Tomorrow")
        app.waitFor(hasText("Snoozed until", substring = true))
        gone(MINUTES)
    }

    @Test
    fun aSwipeSetToNothingLeavesTheRowWhereItIs() {
        open()
        app.waitFor(row(MINUTES))
        app.onNode(row(MINUTES)).performTouchInput { swipeRight() }
        app.waitForIdle()
        app.onNode(row(MINUTES)).assertIsDisplayed()
        app.onNodeWithText("Undo").assertDoesNotExist()
    }

    @Test
    fun whatIsSnoozedWaitsInItsOwnMailbox() {
        val mail = place.open(samples = 200u)
        val list = runBlocking { mail.inbox() }
        val rows = runBlocking { mail.read { store -> store.threads(list, store.conversations(list, null).take(50).map { it.id }) } }
        val (minutes, lisbon) = listOf(MINUTES, LISBON).map { subject -> rows.first { it.subject.orEmpty().endsWith(subject) }.id }
        val day = 24 * 3_600L
        runBlocking {
            mail.snooze(list, minutes, Instant.now().plusSeconds(day))
            mail.snooze(list, lisbon, Instant.now().plusSeconds(5 * day))
        }
        open(mail)
        app.waitFor(row("Inès"))
        openMailbox("Snoozed")
        app.waitFor(hasText("2 waiting"))
        app.waitFor(row(LISBON))
        app.onNode(hasText("Tomorrow, ", substring = true) and isHeading()).assertIsDisplayed()
        fun top(name: String) = app.onNode(row(name)).fetchSemanticsNode().positionInRoot.y
        assertTrue(top(MINUTES) < top(LISBON))
        assertEquals(listOf("Back to Inbox now", "Change time"), spokenActions(LISBON).map { it.label })

        app.onNode(row(LISBON)).performTouchInput { swipeRight() }
        choose("Tomorrow")
        app.waitFor(hasText("Snoozed until", substring = true))

        app.onNode(row(MINUTES)).performTouchInput { longClick() }
        choose("Back to Inbox now")
        app.waitFor(hasText("1 waiting"))
        app.waitFor(hasText("Back in Inbox"))
        app.onNode(row(LISBON)).performTouchInput { swipeLeft() }
        app.waitFor(hasText("Nothing set for later."))
        openMailbox("Inbox")
        app.waitFor(row(MINUTES))
        app.waitFor(row(LISBON))
    }

    @Test
    fun anEmptyDraftsSaysWhatItIsFor() {
        open(place.open(samples = 50u))
        app.waitFor(row(MINUTES))
        openMailbox("Drafts")
        select("Questions about the lease")
        app.onNodeWithContentDescription("Archive").assertIsNotEnabled()
        app.onNodeWithContentDescription("Delete").assertIsEnabled()
        tap("Delete")
        app.waitFor(hasText("Nothing half-written."))
        app.onNodeWithText("Close a letter before sending it and it waits here.").assertIsDisplayed()
    }

    @Test
    fun aSwipeFromTheStartShowsTheMailboxes() {
        open()
        app.waitFor(row(MINUTES))
        app.onNode(mailbox("Trash")).assertDoesNotExist()
        app.onNode(row(MINUTES)).performTouchInput { swipeRight() }
        app.waitFor(mailbox("Trash"))
        app.onNode(mailbox("Inbox")).assertIsSelected()
        pressBack()
        app.waitUntilDoesNotExist(mailbox("Trash"), SLOW)
        app.onNode(row(MINUTES)).performTouchInput { swipeLeft() }
        gone(MINUTES)
    }

    @Test
    fun theListSaysWhoseMailItShows() {
        FakeMailServer("secret").use { server ->
            open(runBlocking { place.twoAccounts(server) })
            app.waitFor(row("Inès"))
            app.waitFor(hasText("All accounts, ", substring = true))
            app.onNode(hasScrollToNodeAction()).performScrollToNode(row("Ada Lovelace"))
            tap("Accounts")
            choose("ada@example.net", isWhole = false)
            app.waitFor(hasText("ada@example.net, 1 unread", substring = true))
            gone("Inès")
            app.onNode(row("Ada Lovelace")).assertIsDisplayed()
            tap("Accounts")
            app.waitFor(hasText("Add account"))
            app.onNode(hasText("ada@example.net", substring = true) and hasAnyAncestor(isPopup())).assertIsSelected()
            choose("Add account")
            app.waitFor(hasContentDescription("Email address"))
            pressBack()
            app.waitFor(row("Ada Lovelace"))
        }
    }

    private val bea = MailAccount(1u, Person("Bea", "bea@example.org", "B", 0u))
    private val ada = MailAccount(2u, Person("Ada", "ada@example.net", "A", 1u))

    @Test
    fun aRefusedPasswordIsUpdatedAboveTheList() {
        val done = mutableListOf<MailListAction>()
        val session = sessionOf(listOf(bea, ada), Link.InStep).copy(refusals = mapOf(2uL to Instant.now()))
        app.setContent { MerleTheme { MailListContent(MailListUiState(session.accounts), session, onAction = done::add) } }
        app.onNodeWithText("The server refused the password of ada@example.net today. Nothing new comes in until it's updated.").assertIsDisplayed()
        app.onNodeWithText("Update password").performClick()
        assertEquals(listOf<MailListAction>(MailListAction.SignInAgain(2u)), app.runOnIdle { done.toList() })
    }

    @Test
    fun nothingCanBeTappedWhileTheRowsAreActedOn() {
        val list = runBlocking { place.open(samples = 50u).readList() }
        val chosen = list.threads.take(2)
        val state = list.uiState.value.copy(selected = chosen.toSet(), acting = chosen.toSet())
        app.setContent { MerleTheme { MailListContent(state, sessionOf(state.accounts, Link.InStep)) {} } }
        for (name in listOf("Archive", "Delete", "Move", "Snooze", "Stop selecting", "Select all", "More")) app.onNodeWithContentDescription(name).assertIsNotEnabled()
    }

    /** Counts the rows that are drawn, each of which asks for the word once. */
    @Suppress("DEPRECATION")
    private class Counting(base: Resources) : Resources(base.assets, base.displayMetrics, base.configuration) {
        var rows = 0

        override fun getString(id: Int): String {
            if (id == R.string.select) rows++
            return super.getString(id)
        }
    }

    @Test
    fun aRowIsDrawnAnewOnlyWhenItChanges() {
        val list = runBlocking { place.open(samples = 50u).readList() }
        var state by mutableStateOf(runBlocking(Dispatchers.Main) {
            list.show(0)
            list.uiState.until { it.rows.isNotEmpty() }
        })
        val session = sessionOf(state.accounts, Link.InStep)
        val drawn = Counting(app.activity.resources)
        app.setContent { CompositionLocalProvider(LocalResources provides drawn) { MerleTheme { MailListContent(state, session) {} } } }
        app.waitFor(row(MINUTES))
        fun drawnFor(change: MailListUiState.() -> MailListUiState): Int {
            val before = app.runOnIdle { drawn.rows.also { state = state.change() } }
            return app.runOnIdle { drawn.rows - before }
        }
        val first = state.lines.threads.first()
        assertEquals("a notice", 0, drawnFor { copy(notice = Notice(Words.Said("Archived"))) })
        assertEquals("something done with another", 0, drawnFor { copy(acting = setOf(lines.threads.last())) })
        assertEquals("a refresh", 0, drawnFor { copy(folders = folders.map { it.copy(unread = it.unread + 1u) }, lines = lines.toList(), rows = rows.mapValues { it.value.copy() }) })
        assertEquals("its own star", 1, drawnFor { copy(rows = rows + (first to rows.getValue(first).copy(starred = true))) })
    }

    @Test
    fun theLargestTextIsNotCutOff() {
        val mail = place.open(samples = 50u)
        val list = runBlocking { mail.readList() }
        val choir = "The choir of Saint-Germain"
        val tab = runBlocking {
            val id = mail.change { store -> store.addTab(choir).also { store.setTabRules(it, listOf(MailRule.Subject("rehearsal"))) } }
            mail.read { store -> store.tabSettings().first { it.id == id } }
        }
        val selecting = list.uiState.value.run { copy(accounts = accounts + ada, selected = lines.threads.toSet()) }
        var state by mutableStateOf<MailListUiState?>(selecting)
        val session = sessionOf(selecting.accounts, Link.InStep)
        app.textSize(2f)
        app.setContent {
            LargestText {
                state?.let { MailListContent(it, session) {} } ?: TabContent(TabUiState(tab, belonging = 2u), RuleKind.entries.associateWith { TextFieldState() }) {}
            }
        }
        for (text in listOf("${selecting.selected.size} selected", "All")) app.assertIsNotCutOff(text)
        tap("More")
        app.waitFor(hasText("Junk"))
        for (text in listOf("Mark read", "Remove star", "Junk")) app.assertIsNotCutOff(text)
        app.onNodeWithText("Junk").performClick()

        app.runOnIdle { state = selecting.copy(selected = emptySet()) }
        tap("Accounts")
        app.waitFor(hasText("Add account"))
        assertEquals(2f, app.onNodeWithText("Add account").fetchSemanticsNode().layoutInfo.density.fontScale)
        for (text in listOf("All accounts", "Ada", "ada@example.net, all read", "Add account")) app.assertIsNotCutOff(text)

        app.runOnIdle { state = null }
        app.waitFor(hasText(choir))
        val lines = listOf("A message comes here when any of these is true.", "From", "Subject has", "rehearsal", "Mailing list", "Learn from what I move here", "2 messages in your Inbox belong here", "Delete tab…")
        for (text in listOf(choir) + lines) app.assertIsNotCutOff(text)
    }

    @After
    fun textIsAsItWas() = app.textSize(1f)

    @Test
    fun scrollingSelectsNothing() {
        open()
        app.waitFor(row("Inès"))
        app.onNode(row("Inès")).performTouchInput { swipeUp(durationMillis = 1_000) }
        app.waitForIdle()
        app.onNodeWithContentDescription("Compose").assertExists()
    }
}
