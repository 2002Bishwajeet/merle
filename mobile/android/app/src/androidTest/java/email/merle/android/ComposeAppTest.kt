package email.merle.android

import androidx.activity.ComponentActivity
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsNotFocused
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isDialog
import androidx.compose.ui.test.isFocused
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.text.TextLayoutResult
import androidx.lifecycle.SavedStateHandle
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.compose.ComposeAction
import email.merle.android.compose.ComposeBar
import email.merle.android.compose.ComposeScreen
import email.merle.android.compose.ComposeUiState
import email.merle.android.compose.ComposeViewModel
import email.merle.android.compose.Letter
import email.merle.android.design.MerleTheme
import email.merle.core.DraftState
import email.merle.core.RichText
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

/** Writing a message in the app, from the list and back to it. */
@OptIn(ExperimentalTestApi::class)
@RunWith(AndroidJUnit4::class)
class ComposeAppTest {
    private val place = TestMail()
    private val app = createAndroidComposeRule<ComponentActivity>()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    private fun row(name: String) = hasContentDescription(name, substring = true)

    private fun isField(name: String) = SemanticsMatcher.expectValue(SemanticsProperties.HintText, name)

    private fun field(name: String) = app.onNode(isField(name))

    private fun tap(name: String) = app.onNodeWithContentDescription(name).performClick()

    private fun compose() {
        app.waitFor(hasContentDescription("Compose"))
        tap("Compose")
        app.waitFor(isField("Message"))
    }

    @Test
    fun aDraftIsWrittenFormattedFoundAgainAndDeleted() {
        val mail = place.open(samples = 50u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        compose()
        field("To").performTextInput("mar")
        app.waitFor(hasText("marek@example.org", substring = true))
        app.onNode(hasText("marek@example.org", substring = true) and hasClickAction()).performClick()
        app.waitFor(hasContentDescription("Remove Marek Dvořák"))
        field("Subject").performTextInput("Lisbon in March")
        field("Subject").performImeAction()
        field("Message").performTextInput("The night train on ")
        tap("Formatting")
        app.onNodeWithContentDescription("Bold").assertIsOff().performClick()
        field("Message").performTextInput("Thursday")
        app.onNodeWithContentDescription("Bold").assertIsOn()
        tap("Bulleted list")
        field("Message").performTextInput("\n")
        field("Message").performTextInput("milk")
        val written = "• The night train on Thursday\n• milk"
        field("Message").assertTextEquals(written)
        tap("Close")
        app.waitFor(hasText("Saved in Drafts"))

        app.chooseMailbox("Drafts")
        app.waitFor(row("Lisbon in March"))
        app.onNode(row("Lisbon in March")).performClick()
        app.waitFor(isField("Message"))
        field("Message").assertTextEquals(written)
        tap("Delete draft")
        app.onNode(hasText("Delete") and hasClickAction() and hasAnyAncestor(isDialog())).performClick()
        app.waitUntilDoesNotExist(row("Lisbon in March"), SLOW)
    }

    @Test
    fun theEndOfAPastedTextIsInSight() {
        val mail = place.open(samples = 50u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        compose()
        val lines = (1..40).joinToString("\n") { "Line $it" }
        field("Message").performTextInput(lines)
        app.waitForIdle()
        val message = field("Message").assertTextEquals(lines).fetchSemanticsNode()
        assertTrue("it all fits on the screen", message.boundsInRoot.height < message.size.height)
        val shown = message.boundsInRoot.bottom - message.positionInRoot.y
        assertEquals("the cursor is out of sight", message.size.height.toFloat(), shown, 1f)
    }

    @Test
    fun anAnswerShowsWhatItAnswers() {
        val mail = place.open(samples = 50u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        app.waitFor(row("Inès"))
        app.onNode(row("Inès")).performClick()
        app.waitFor(hasContentDescription("Reply"))
        tap("Reply")
        app.waitFor(isField("Message"))
        app.onNode(hasText(" wrote", substring = true) and hasClickAction()).performScrollTo().performClick()
        app.waitFor(hasText("> ", substring = true))
        app.onNode(SemanticsMatcher("shows everyone it goes to") { it.config.getOrNull(SemanticsActions.OnClick)?.label == "Show everyone it goes to, and the subject" }).performClick()
        field("Subject").assertTextContains("Re: ", substring = true)
        // Back on the conversation, which still works.
        tap("Close")
        app.waitUntilDoesNotExist(isField("Message"), SLOW)
        app.waitFor(hasContentDescription("Reply"))
    }

    @Test
    fun replyToAllAndForwardOpenFromTheReader() {
        val mail = place.open(samples = 50u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        app.waitFor(row("Minutes from Thursday"))
        app.onNode(row("Minutes from Thursday")).performClick()
        app.waitFor(hasContentDescription("More"))
        tap("More")
        app.onNodeWithText("Reply all").performClick()
        app.waitFor(isField("Message"))
        app.onNodeWithText("Marek Dvořák, Nora Lindqvist, Carol Jones").assertExists()
        tap("Close")
        app.waitUntilDoesNotExist(isField("Message"), SLOW)

        app.waitFor(hasContentDescription("More"))
        tap("More")
        app.onNodeWithText("Forward").performClick()
        app.waitFor(isField("Message"))
        field("Subject").assertTextContains("Fwd: Minutes from Thursday")
        field("To").assertTextEquals("")
    }

    @Test
    fun aFieldSaysItsNameAndWhatIsTypedInIt() {
        val mail = place.open(samples = 20u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        compose()
        for ((name, text) in listOf("To" to "zoe@example.org", "Subject" to "Lisbon", "Message" to "On Thursday")) {
            field(name).performTextInput(text)
            // The name isn't the field's description, which TalkBack would read instead of the text.
            field(name).assertTextEquals(text).assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.ContentDescription))
        }
    }

    @Test
    fun whatStopsAMessageIsToldOverIt() {
        val mail = place.open(samples = 20u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        compose()
        app.onNodeWithText("Send").performClick()
        app.waitFor(hasText("Add a recipient to send the message."))
        field("Message").assertIsDisplayed()
    }

    @Test
    fun onlyWhatHasSomethingInItIsDeletedWithAQuestion() {
        val mail = place.open(samples = 20u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        compose()
        tap("Delete draft")
        app.waitUntilDoesNotExist(isField("Message"), SLOW)
        compose()
        field("Message").performTextInput("On Thursday")
        tap("Delete draft")
        app.waitFor(hasText("Delete this draft?"))
    }

    @Test
    fun whatWasTypedAMomentAgoIsNotDeletedUnasked() {
        val state = DraftState(encrypted = false, canEncrypt = false, encryption = "", notes = emptyList(), problem = null, files = emptyList(), blank = true, saved = null)
        val actions = mutableListOf<ComposeAction>()
        app.setContent { MerleTheme { ComposeBar(ComposeUiState(state = state), Letter(RichText("On Thursday", emptyList())), {}, actions::add) } }
        tap("Delete draft")
        app.onNodeWithText("Delete this draft?").assertIsDisplayed()
        assertTrue(actions.isEmpty())
    }

    @Test
    fun theLargestTextShowsWhoItGoesToInFull() {
        val mail = place.open(samples = 20u)
        val account = runBlocking { mail.read { it.accounts().single().id } }
        val model = ComposeViewModel(mail, SavedStateHandle()) { mail.read { it.write(account) } }
        app.setContent { LargestText { ComposeScreen(model) {} } }
        app.waitFor(isField("To"))
        for (address in listOf("ada@example.org", "nora@example.org", "theodore.marchand.junior@example.org")) {
            field("To").performTextInput(address)
            field("To").performImeAction()
            val drawn = mutableListOf<TextLayoutResult>()
            // The sheet around it is one thing to tap, and speaks for the texts in it.
            app.onNodeWithText(address, useUnmergedTree = true).performSemanticsAction(SemanticsActions.GetTextLayoutResult) { assertTrue(it(drawn)) }
            assertFalse(address, drawn.single().run { isLineEllipsized(lineCount - 1) })
        }
    }

    @Test
    fun filesOnTheirWayAreShown() {
        val mail = place.open(samples = 20u)
        val account = runBlocking { mail.read { it.accounts().single().id } }
        val model = ComposeViewModel(mail, SavedStateHandle()) { mail.read { it.write(account) } }
        app.setContent { MerleTheme { ComposeScreen(model) {} } }
        app.waitFor(isField("Message"))
        val files = OtherApp(place.directory)
        val comes = files.stalls()
        app.runOnUiThread { model.on(ComposeAction.Attach(listOf(files.picked("map.png", ByteArray(2_000)), files.picked("plan.png", ByteArray(2_000))))) }
        app.waitFor(hasText("Attaching 2 files"))
        comes.countDown()
        app.waitFor(hasText("plan.png"))
        app.waitUntilDoesNotExist(hasText("Attaching", substring = true), SLOW)
        app.onNodeWithText("map.png").assertExists()
    }

    @Test
    fun turningThePhoneLeavesTheCursorAlone() {
        val mail = place.open(samples = 20u)
        val account = runBlocking { mail.read { it.accounts().single().id } }
        val model = ComposeViewModel(mail, SavedStateHandle()) { mail.read { it.write(account) } }
        val screen = StateRestorationTester(app)
        screen.setContent { MerleTheme { ComposeScreen(model) {} } }
        app.waitFor(isField("To") and isFocused())
        field("Message").performClick().assertIsFocused()
        screen.emulateSavedInstanceStateRestore()
        app.waitFor(isField("Message"))
        field("To").assertIsNotFocused()
    }

    @Test
    fun aMessageGoesOutAndARefusedOneOpensAgainWithTheReason() {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            runBlocking { mail.signIn("bea@example.org", "secret", server.servers) }
            app.setContent { MerleTheme { MerleApp(mail) } }
            app.waitFor(hasText("Inbox"))
            compose()
            field("To").performTextInput("ada@example.org")
            field("Subject").performTextInput("Thursday")
            field("Message").performTextInput("I will be there.")
            app.onNodeWithText("Send").performClick()
            app.waitFor(hasText("Sent"))
            assertTrue("I will be there." in server.sent.single())

            compose()
            field("To").performTextInput("refused@example.org")
            field("Message").performTextInput("Is this you?")
            app.onNodeWithText("Send").performClick()
            app.waitFor(hasText("Send anyway"))
            app.onNodeWithText("Send anyway").performClick()
            app.waitFor(hasText("nobody here has that address", substring = true))
            app.onNodeWithText("Open message").performClick()
            app.waitFor(isField("Message"))
            field("Message").assertTextEquals("Is this you?")
            app.onNodeWithText("nobody here has that address", substring = true).assertExists()
            tap("Close")
            app.waitUntilDoesNotExist(hasText("nobody here has that address", substring = true), SLOW)
            assertEquals(1, server.sent.size)
        }
    }

    @Test
    fun aRefusedMessageIsPutRightAndSentAgain() {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            runBlocking { mail.signIn("bea@example.org", "secret", server.servers) }
            app.setContent { MerleTheme { MerleApp(mail) } }
            app.waitFor(hasText("Inbox"))
            compose()
            field("To").performTextInput("refused@example.org")
            field("To").performImeAction()
            field("Subject").performTextInput("Thursday")
            field("Message").performTextInput("Is this you?")
            app.onNodeWithText("Send").performClick()
            app.waitFor(hasText("nobody here has that address", substring = true))
            app.onNodeWithText("Open message").performClick()
            app.waitFor(hasContentDescription("Remove refused@example.org"))
            tap("Remove refused@example.org")
            field("To").performTextInput("ada@example.org")
            app.onNodeWithText("Send").performClick()
            app.waitFor(hasText("Sent"))
            assertTrue("Is this you?" in server.sent.single())
            app.onNodeWithText("nobody here has that address", substring = true).assertDoesNotExist()
        }
    }
}
