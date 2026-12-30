package email.merle.android

import androidx.activity.ComponentActivity
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertHasClickAction
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsNotFocused
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isFocused
import androidx.compose.ui.test.isHeading
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.lifecycle.SavedStateHandle
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.design.MerleTheme
import email.merle.android.search.Found
import email.merle.android.search.SearchContent
import email.merle.android.search.SearchScreen
import email.merle.android.search.SearchUiState
import email.merle.android.search.SearchViewModel
import email.merle.android.session.Link
import email.merle.android.session.SessionViewModel
import email.merle.core.FoundEmail
import email.merle.core.MailStore
import email.merle.core.Person
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

private const val SLOW = 30_000L

/** Searching in the app, from the list and back to it. */
@OptIn(ExperimentalTestApi::class)
@RunWith(AndroidJUnit4::class)
class SearchAppTest {
    private val place = TestMail()
    private val app = createAndroidComposeRule<ComponentActivity>()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    private val field = SemanticsMatcher.expectValue(SemanticsProperties.HintText, "Search mail")

    private fun row(vararg says: String) = says.map { hasContentDescription(it, substring = true) }.reduce(SemanticsMatcher::and)

    private fun pressBack() = app.runOnUiThread { app.activity.onBackPressedDispatcher.onBackPressed() }

    private fun waitFor(matcher: SemanticsMatcher) = app.waitUntilAtLeastOneExists(matcher, SLOW)

    /** To be tapped, which goes beyond what is drawn. */
    private fun SemanticsNodeInteraction.assertIsBigEnough() = apply {
        val (box, density) = fetchSemanticsNode().run { touchBoundsInRoot to layoutInfo.density }
        with(density) { assertTrue("$box", box.width.toDp() > 47.5.dp && box.height.toDp() > 47.5.dp) }
    }

    private fun recent(mail: MailRepository) = runBlocking { mail.read(MailStore::recentSearches) }

    private fun search(mail: MailRepository, text: String? = null) {
        app.setContent { MerleTheme { MerleApp(mail) } }
        waitFor(hasText("Search mail") and hasClickAction())
        app.onNodeWithText("Search mail").performClick()
        waitFor(field and isFocused())
        if (text != null) app.onNode(field).performTextInput(text)
    }

    /** With an account on [server], whose mail so far is on the phone. */
    private fun signedIn(server: FakeMailServer) = place.open().also { mail -> runBlocking { mail.signedIn(server) } }

    @Test
    fun aResultOpensAndBackGoesToTheResultsAndThenToTheList() {
        val mail = place.open(samples = 50u)
        search(mail, "minutes")
        waitFor(row("Marek Dvořák", "Minutes from Thursday"))
        assertTrue(recent(mail).isEmpty())
        app.onNodeWithText("1 message on this phone").assertExists()
        app.onNode(row("Marek Dvořák")).performClick()
        waitFor(hasText("the caretaker has the plan of the stage", substring = true))
        app.waitUntil(SLOW) { recent(mail) == listOf("minutes") }
        // It doesn't go back to the Inbox.
        app.onNodeWithContentDescription("Back").assertExists()
        pressBack()
        waitFor(row("Marek Dvořák", "Minutes from Thursday"))
        app.onNode(field).assertTextEquals("minutes").assertIsNotFocused()
        app.onNodeWithContentDescription("Back").performClick()
        waitFor(hasText("Inbox") and isHeading())
        app.waitUntilDoesNotExist(field, SLOW)
    }

    @Test
    fun aResultInTheMiddleOfAConversationOpensThere() {
        search(place.open(samples = 50u), "book and a half")
        waitFor(row("Lisbon in March"))
        app.onNode(row("Lisbon in March")).performClick()
        waitFor(hasText("Eleven hours is a book and a half.", substring = true) and !hasClickAction())
    }

    @Test
    fun whatIsArchivedInTheReaderLeavesTheResultsOfItsFolder() {
        search(place.open(samples = 50u), "minutes")
        waitFor(row("Marek Dvořák"))
        app.onNodeWithText("Inbox").performClick()
        app.onNodeWithText("Inbox").assertIsOn()
        waitFor(row("Marek Dvořák"))
        app.onNode(row("Marek Dvořák")).performClick()
        waitFor(hasContentDescription("Archive"))
        app.onNodeWithContentDescription("Archive").performClick()
        waitFor(field)
        waitFor(hasText("Archived"))
        waitFor(hasText("Nothing on this phone"))
        app.onNode(row("Marek Dvořák")).assertDoesNotExist()
    }

    @Test
    fun aDraftThatIsFoundIsGoneOnWith() {
        search(place.open(samples = 50u), "before I sign")
        waitFor(row("Questions about the lease"))
        app.onNode(row("Questions about the lease")).performClick()
        waitFor(SemanticsMatcher.expectValue(SemanticsProperties.HintText, "Subject"))
    }

    @Test
    fun ofTwoDraftsInOneConversationTheOneFoundOpens() {
        search(place.open(samples = 50u), "the inventory")
        waitFor(row("The list of furniture"))
        app.onNode(row("The list of furniture")).performClick()
        waitFor(SemanticsMatcher.expectValue(SemanticsProperties.HintText, "Subject") and hasText("The list of furniture"))
    }

    @Test
    fun theLastSearchesRunAgainAndAreRemoved() {
        val mail = place.open(samples = 50u)
        search(mail)
        for (text in listOf("lisbon", "ferry", "invoice")) {
            app.onNode(field).performTextReplacement(text)
            app.onNode(field).performImeAction()
            app.waitUntil(SLOW) { recent(mail).firstOrNull() == text }
        }
        app.onNodeWithContentDescription("Clear").performClick()
        waitFor(hasText("Recent") and isHeading())
        app.onNode(field).assertIsFocused()
        app.onNodeWithContentDescription("Remove ferry").assertIsBigEnough().performClick()
        app.waitUntilDoesNotExist(hasText("ferry"), SLOW)
        assertEquals(listOf("invoice", "lisbon"), recent(mail))
        app.onNodeWithText("lisbon").assertIsBigEnough().performClick()
        waitFor(row("Nora Lindqvist"))
        app.onNode(field).assertTextEquals("lisbon").assertIsNotFocused()
        app.waitUntil(SLOW) { recent(mail) == listOf("lisbon", "invoice") }
        app.onNodeWithContentDescription("Clear").performClick()
        waitFor(hasText("Clear all"))
        app.onNodeWithContentDescription("Clear all recent searches").performClick()
        app.waitUntilDoesNotExist(hasText("Recent"), SLOW)
        assertTrue(recent(mail).isEmpty())
    }

    @Test
    fun rowsStayWhereTheyAreWhileTheServerAddsOthers() {
        FakeMailServer("secret").use { server ->
            server.inbox += listOf("Invoice 1", "Invoice 2")
            val mail = signedIn(server)
            server.inbox += List(8) { "Invoice ${it + 3}" }
            val stall = server.searchesStall()
            val model = runBlocking { SearchViewModel(mail, mail.inbox(), SavedStateHandle()) }
            app.setContent { MerleTheme { SearchScreen(model, { _, _ -> }) {} } }
            app.onNode(field).performTextInput("invoice")
            waitFor(row("Invoice 1"))
            waitFor(hasText("Searching the server"))
            val rows = listOf(row("Invoice 1,"), row("Invoice 2,"), hasText("2 messages on this phone"))
            val before = rows.map { app.onNode(it).getUnclippedBoundsInRoot() }
            stall.countDown()
            waitFor(row("Invoice 10", "Not on this phone yet"))
            assertEquals(before, rows.map { app.onNode(it).getUnclippedBoundsInRoot() })
            // Which is all that tells TalkBack of them.
            app.onNode(rows.last()).assert(SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, "8 messages from the server"))
            app.waitUntilDoesNotExist(hasText("Searching the server"), SLOW)
        }
    }

    @Test
    fun theServerIsAskedForMoreNearTheEndOfTheList() {
        FakeMailServer("secret").use { server ->
            server.inbox += "Invoice 1"
            val mail = signedIn(server)
            server.inbox += List(70) { "Invoice ${it + 2}" }
            val model = runBlocking { SearchViewModel(mail, mail.inbox(), SavedStateHandle()) }
            app.setContent { MerleTheme { SearchScreen(model, { _, _ -> }) {} } }
            app.onNode(field).performTextInput("invoice")
            app.waitUntil(SLOW) { model.uiState.value.found?.added?.isNotEmpty() == true }
            app.waitForIdle()
            assertTrue(model.uiState.value.found!!.added.size < 70)
            while (model.uiState.value.found!!.added.size < 70) {
                val size = model.uiState.value.found!!.added.size
                app.onNode(hasScrollToIndexAction()).performSemanticsAction(SemanticsActions.ScrollToIndex) { assertTrue(it(size)) }
                app.waitUntil(SLOW) { model.uiState.value.found!!.added.size > size }
            }
            app.waitUntil(SLOW) { model.uiState.value.found!!.unfinished.isEmpty() }
        }
    }

    @Test
    fun anEmailOnlyTheServerHasSaysWhyItDoesNotOpen() {
        FakeMailServer("secret").use { server ->
            server.inbox += "Invoice 1"
            val mail = signedIn(server)
            val session = SessionViewModel(mail)
            app.setContent { MerleTheme { MerleApp(mail, session) } }
            app.waitUntil(SLOW) { session.uiState.value.link == Link.InStep }
            server.inbox += "Invoice 2"
            app.onNodeWithText("Search mail").performClick()
            waitFor(field)
            app.onNode(field).performTextInput("invoice")
            waitFor(row("Invoice 2", "Not on this phone yet"))
            app.onNode(row("Invoice 2")).performClick()
            waitFor(hasText("It opens once its folder is on this phone.", substring = true))
            app.onNode(field).assertExists()
        }
    }

    @Test
    fun aServerThatCannotBeAskedIsSaidQuietlyAndCanBeAskedAgain() {
        search(place.open(samples = 50u), "minutes")
        waitFor(hasText("Only mail on this phone was searched."))
        app.onNode(row("Marek Dvořák")).assertExists()
        app.onNodeWithText("This phone no longer has the password of bea@example.org.").assertExists()
        app.onNodeWithText("Search on server").assertIsBigEnough()
    }

    @Test
    fun aServerIsAskedAgainWithTheButton() {
        FakeMailServer("secret").use { server ->
            server.inbox += "Invoice 1"
            val mail = signedIn(server)
            server.inbox += "Invoice 2"
            val account = runBlocking { mail.read { it.accounts().single().id } }
            place.passwords.removeAll()
            search(mail, "invoice")
            waitFor(hasText("Search on server"))
            place.passwords.save(account, "secret")
            app.onNodeWithText("Search on server").performClick()
            waitFor(row("Invoice 2", "Not on this phone yet"))
        }
    }

    @Test
    fun nothingFoundInOneFolderOffersEveryFolder() {
        FakeMailServer("secret").use { server ->
            server.inbox += "Invoice 1"
            search(signedIn(server), "zeppelin")
            waitFor(hasText("Nothing for “zeppelin”") and isHeading())
            app.onNodeWithText("Search every folder").assertDoesNotExist()
            app.onNodeWithText("Inbox").performClick()
            waitFor(hasText("Only Inbox was searched."))
            app.onNodeWithText("Search every folder").performClick()
            app.waitUntilDoesNotExist(hasText("Only Inbox was searched."), SLOW)
            app.onNodeWithText("Every folder").assertIsOn()
            waitFor(hasText("Nothing for “zeppelin”"))
            app.onNodeWithText("Clear").performClick()
            app.waitUntilDoesNotExist(hasText("Nothing for “zeppelin”"), SLOW)
            app.onNode(field).assertTextEquals("")
        }
    }

    @Test
    fun wordsNoEmailHasTogetherAreSaidToBeSo() {
        search(place.open(samples = 50u), "lease rehearsal")
        waitFor(hasText("No message here has all of these words. Showing messages with any of them."))
    }

    @Test
    fun turningThePhoneLeavesWhatWasTypedAndTheCursorAlone() {
        val mail = place.open(samples = 50u)
        val model = runBlocking { SearchViewModel(mail, mail.inbox(), SavedStateHandle()) }
        val screen = StateRestorationTester(app)
        screen.setContent { MerleTheme { SearchScreen(model, { _, _ -> }) {} } }
        waitFor(field and isFocused())
        app.onNode(field).performTextInput("minutes")
        app.onNode(field).performImeAction()
        waitFor(row("Marek Dvořák"))
        screen.emulateSavedInstanceStateRestore()
        waitFor(row("Marek Dvořák"))
        app.onNode(field).assertTextEquals("minutes").assertIsNotFocused()
    }

    @Test
    fun talkBackHearsWhatEachThingIs() {
        search(place.open(samples = 50u), "berths")
        waitFor(row("Unread", "Nora Lindqvist", "Lisbon in March", "The night train is back"))
        app.onNode(row("Nora Lindqvist")).assertHasClickAction()
        // The name isn't the field's description, which TalkBack would read instead of the text.
        app.onNode(field).assertTextEquals("berths").assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.ContentDescription))
        app.onNodeWithText("Every folder").assertIsOn().assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.RadioButton))
        for (name in listOf("Back", "Clear")) app.onNodeWithContentDescription(name).assertIsBigEnough()
    }

    @Test
    fun theLargestTextIsNotCutOff() {
        val folder = runBlocking { place.open(samples = 20u).read(MailStore::folders) }.first()
        val long = "the winter poster from the studio in Lisbon"
        val nothing = Found(long, false, emptyList(), 0, false, emptyList(), emptySet())
        val refused = nothing.copy(unfinished = listOf(1uL), refusals = mapOf(1uL to Words.Said("Merle can't reach imap.example.org on port 993.")), anyWord = true)
        val row = FoundEmail(1uL, folder.id, null, Person("Marek Dvořák", "marek@example.org", "M", 0u), "Minutes", null, "", encrypted = true, unread = true, starred = false)
        val states = listOf(
            SearchUiState(folder, found = Found(long, true, listOf(1uL), 0, false, emptyList(), emptySet(), rows = mapOf(1uL to row))) to listOf("Marek Dvořák", "Minutes", "Not on this phone yet"),
            SearchUiState(recent = listOf(long, "passport")) to listOf("Recent", "Clear all", long, "passport"),
            SearchUiState(folder, false, found = nothing) to listOf("Every folder", "Nothing for “$long”", "Only ${folder.name.lowercase().replaceFirstChar(Char::uppercase)} was searched.", "Search every folder", "Clear"),
            SearchUiState(folder, found = refused) to listOf(
                "Nothing on this phone", "Only mail on this phone was searched.", "Merle can't reach imap.example.org on port 993.", "Search on server",
                "No message here has all of these words. Showing messages with any of them.",
            ),
        )
        var shown by mutableStateOf(states.first().first)
        app.setContent {
            CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, fontScale = 2f)) { MerleTheme { SearchContent(shown, TextFieldState()) {} } }
        }
        for ((state, texts) in states) {
            shown = state
            for (text in texts) {
                val drawn = mutableListOf<TextLayoutResult>()
                val node = app.onNodeWithText(text, useUnmergedTree = true)
                node.performSemanticsAction(SemanticsActions.GetTextLayoutResult) { assertTrue(it(drawn)) }
                assertFalse(text, drawn.single().run { didOverflowHeight || (0..<lineCount).any { isLineEllipsized(it) || getLineRight(it) > size.width } })
                val (box, screen) = node.getUnclippedBoundsInRoot() to app.onNode(isRoot()).getUnclippedBoundsInRoot()
                assertTrue(text, box.left >= 0.dp && box.right <= screen.right)
            }
        }
    }
}
