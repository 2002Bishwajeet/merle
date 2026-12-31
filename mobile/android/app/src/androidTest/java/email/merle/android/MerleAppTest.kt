package email.merle.android

import androidx.activity.ComponentActivity
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isHeading
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeLeft
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.viewModelScope
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.Words
import email.merle.android.design.MerleTheme
import email.merle.android.list.MailListAction
import email.merle.android.list.MailListContent
import email.merle.android.list.MailListUiState
import email.merle.android.reader.ReaderScreen
import email.merle.android.reader.ReaderViewModel
import email.merle.android.session.Link
import email.merle.android.session.SessionViewModel
import email.merle.android.signin.SignInScreen
import email.merle.android.signin.SignInViewModel
import email.merle.android.signin.typed
import email.merle.core.FolderRole
import email.merle.core.FoundServers
import email.merle.core.Listed
import email.merle.core.MailAccount
import email.merle.core.Person
import kotlinx.coroutines.isActive
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

/** The app as it is used, from the first screen to the last. */
@OptIn(ExperimentalTestApi::class)
@RunWith(AndroidJUnit4::class)
class MerleAppTest {
    private val place = TestMail()
    private val app = createAndroidComposeRule<ComponentActivity>()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    private fun row(name: String) = hasContentDescription(name, substring = true)

    private fun pressBack() = app.runOnUiThread { app.activity.onBackPressedDispatcher.onBackPressed() }

    @Test
    fun signingInGoesAsFarAsTheServerThatCannotBeReached() {
        val mail = place.open()
        val signIn = SignInViewModel(mail, SavedStateHandle(), { FoundServers(null, "Nothing found.", false) }) { error("signed in") }
        val session = SessionViewModel(mail)
        app.setContent { MerleTheme { SignInScreen(mail, session, signIn) } }

        app.onNodeWithText("Get started").performClick()
        app.onNodeWithText("What's your email address?").assertIsDisplayed()
        pressBack()
        app.onNodeWithText("Get started").performClick()
        app.onNodeWithContentDescription("Email address").performTextInput("bea@example.org")
        app.onNodeWithContentDescription("Email address").performImeAction()

        app.waitFor(hasText("Servers and password"))
        app.onNode(hasText("App password") and hasSetTextAction()).performScrollTo().performTextInput("secret")
        for ((label, port) in listOf("Incoming, IMAP" to "993", "Outgoing, SMTP" to "465")) {
            app.onNode(hasText(label) and hasSetTextAction()).performScrollTo().performTextInput("127.0.0.1")
            app.onNode(hasText(port) and hasSetTextAction()).performScrollTo().performTextReplacement("1")
        }
        app.onNodeWithText("Sign in").performScrollTo().performClick()

        app.waitFor(hasText("127.0.0.1", substring = true) and !hasSetTextAction())
        app.onNode(hasText("127.0.0.1", substring = true) and !hasSetTextAction()).performScrollTo().assertIsDisplayed()
        assertEquals("secret", signIn.fields.password.typed)
    }

    @Test
    fun anEncryptedEmailOpensAndTheListIsThereAgain() {
        val mail = place.open(samples = 200u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        app.waitFor(row("Inès"))
        app.onNode(hasText("Inbox") and isHeading()).assertIsDisplayed()
        app.onNode(row("Inès")).performClick()
        app.waitFor(hasText("Madame Roy", substring = true))
        app.onNodeWithText("Signed by ines@example.org", substring = true).assertExists()
        pressBack()
        app.waitFor(row("Inès"))
        // No password came with the sample mail.
        app.onNodeWithText("Sign in again").performScrollTo().performClick()
        app.waitFor(hasText("App password"))
    }

    @Test
    fun theReaderFilesItsConversationInItsOwnFolder() {
        val mail = place.open(samples = 200u)
        val inbox = runBlocking { mail.inbox() }
        val thread = runBlocking { mail.read { it.conversations(inbox, null).first().id } }
        val list = runBlocking { mail.list() }
        app.waitUntil(SLOW) { list.uiState.value.folder != null }
        app.runOnUiThread { list.choose(list.uiState.value.folders.first { it.role == FolderRole.SENT }) }
        val reader = ReaderViewModel(mail, inbox, thread)
        app.setContent { MerleTheme { ReaderScreen(reader, list, isLeft = false, { _, _, _ -> }) {} } }
        app.waitFor(hasContentDescription("Archive"))
        app.onNodeWithContentDescription("Archive").performClick()
        app.waitUntil(SLOW) { list.uiState.value.notice != null }
        assertEquals(Words.Counted(R.plurals.archived, 1), list.uiState.value.notice?.words)
        assertFalse(thread in runBlocking { mail.read { it.conversations(inbox, null) } }.map(Listed::id))
    }

    @Test
    fun aReaderThatIsLeftEndsWhatIsUnderWay() {
        val mail = place.open(samples = 200u)
        val inbox = runBlocking { mail.inbox() }
        val reader = ReaderViewModel(mail, inbox, runBlocking { mail.read { it.conversations(inbox, null).first().id } })
        val list = runBlocking { mail.list() }
        var isLeft by mutableStateOf(false)
        app.setContent { MerleTheme { ReaderScreen(reader, list, isLeft, { _, _, _ -> }) {} } }
        assertTrue(app.runOnIdle { reader.viewModelScope.isActive })
        isLeft = true
        assertFalse(app.runOnIdle { reader.viewModelScope.isActive })
    }

    @Test
    fun anInboxThatNeverSyncedSaysWhy() {
        var isAsked = false
        val accounts = listOf(MailAccount(1u, Person("Bea", "bea@example.org", "B", 0u)))
        val state = MailListUiState(accounts, scope = 1u)
        app.setContent { MerleTheme { MailListContent(state, sessionOf(accounts, Link.NoPassword(Words.Said("no password")))) { isAsked = it == MailListAction.SignInAgain(1u) } } }
        app.onNodeWithText("no password").assertIsDisplayed()
        app.onNodeWithText("Sign in again").performClick()
        assertTrue(app.runOnIdle { isAsked })
    }

    @Test
    fun aRowSwipedAwayIsArchivedAndUndoBringsItBack() {
        val mail = place.open(samples = 200u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        app.waitFor(row("Minutes from Thursday"))
        app.onNode(row("Minutes from Thursday")).performTouchInput { swipeLeft() }
        app.waitFor(hasText("Archived"))
        app.waitUntilDoesNotExist(row("Minutes from Thursday"), SLOW)
        app.onNodeWithText("Undo").performClick()
        app.waitFor(row("Minutes from Thursday"))
    }
}
