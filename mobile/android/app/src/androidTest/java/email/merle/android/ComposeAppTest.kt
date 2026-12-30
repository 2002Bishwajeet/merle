package email.merle.android

import androidx.activity.ComponentActivity
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isDialog
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.design.MerleTheme
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

private const val SLOW = 30_000L

/** Writing a message in the app, from the list and back to it. */
@OptIn(ExperimentalTestApi::class)
@RunWith(AndroidJUnit4::class)
class ComposeAppTest {
    private val place = TestMail()
    private val app = createAndroidComposeRule<ComponentActivity>()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    private fun row(name: String) = hasContentDescription(name, substring = true)

    private fun waitFor(matcher: SemanticsMatcher) = app.waitUntilAtLeastOneExists(matcher, SLOW)

    private fun field(name: String) = app.onNodeWithContentDescription(name)

    private fun tap(name: String) = app.onNodeWithContentDescription(name).performClick()

    private fun compose() {
        waitFor(hasContentDescription("Compose"))
        tap("Compose")
        waitFor(hasContentDescription("Message"))
    }

    @Test
    fun aDraftIsWrittenFormattedFoundAgainAndDeleted() {
        val mail = place.open(samples = 50u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        compose()
        field("To").performTextInput("mar")
        waitFor(hasText("marek@example.org", substring = true))
        app.onNode(hasText("marek@example.org", substring = true) and hasClickAction()).performClick()
        waitFor(hasContentDescription("Remove Marek Dvořák"))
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
        waitFor(hasText("Saved in Drafts"))

        app.onNodeWithText("Inbox").performClick()
        waitFor(hasText("Drafts"))
        app.onNodeWithText("Drafts").performClick()
        waitFor(row("Lisbon in March"))
        app.onNode(row("Lisbon in March")).performClick()
        waitFor(hasContentDescription("Message"))
        field("Message").assertTextEquals(written)
        tap("Delete draft")
        app.onNode(hasText("Delete") and hasClickAction() and hasAnyAncestor(isDialog())).performClick()
        app.waitUntilDoesNotExist(row("Lisbon in March"), SLOW)
    }

    @Test
    fun anAnswerShowsWhatItAnswers() {
        val mail = place.open(samples = 50u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        waitFor(row("Inès"))
        app.onNode(row("Inès")).performClick()
        waitFor(hasContentDescription("Reply"))
        tap("Reply")
        waitFor(hasContentDescription("Message"))
        app.onNode(hasText(" wrote", substring = true) and hasClickAction()).performScrollTo().performClick()
        waitFor(hasText("> ", substring = true))
        app.onNode(SemanticsMatcher("shows everyone it goes to") { it.config.getOrNull(SemanticsActions.OnClick)?.label == "Show everyone it goes to, and the subject" }).performClick()
        field("Subject").assertTextContains("Re: ", substring = true)
        // Back on the conversation, which still works.
        tap("Close")
        app.waitUntilDoesNotExist(hasContentDescription("Message"), SLOW)
        waitFor(hasContentDescription("Reply"))
    }

    @Test
    fun aMessageGoesOutAndARefusedOneOpensAgainWithTheReason() {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            runBlocking { mail.signIn("bea@example.org", "secret", server.servers) }
            app.setContent { MerleTheme { MerleApp(mail) } }
            waitFor(hasText("Inbox"))
            compose()
            field("To").performTextInput("ada@example.org")
            field("Subject").performTextInput("Thursday")
            field("Message").performTextInput("I will be there.")
            app.onNodeWithText("Send").performClick()
            waitFor(hasText("Sent"))
            assertTrue("I will be there." in server.sent.single())

            compose()
            field("To").performTextInput("refused@example.org")
            field("Message").performTextInput("Is this you?")
            app.onNodeWithText("Send").performClick()
            waitFor(hasText("Send anyway"))
            app.onNodeWithText("Send anyway").performClick()
            waitFor(hasText("nobody here has that address", substring = true))
            app.onNodeWithText("Open message").performClick()
            waitFor(hasContentDescription("Message"))
            field("Message").assertTextEquals("Is this you?")
            app.onNodeWithText("nobody here has that address", substring = true).assertExists()
            tap("Close")
            app.waitUntilDoesNotExist(hasText("nobody here has that address", substring = true), SLOW)
            assertEquals(1, server.sent.size)
        }
    }
}
