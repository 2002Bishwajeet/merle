package email.merle.android

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.print.PrintManager
import androidx.activity.ComponentActivity
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isDialog
import androidx.compose.ui.test.isToggleable
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.data.Words
import email.merle.android.design.MerleTheme
import email.merle.android.list.MailListViewModel
import email.merle.android.reader.FileId
import email.merle.android.reader.FileState
import email.merle.android.reader.ReaderAction
import email.merle.android.reader.ReaderContent
import email.merle.android.reader.ReaderScreen
import email.merle.core.FolderRole
import email.merle.core.TrustTone
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

private const val SLOW = 30_000L

/** What can be done with an email in the reader, as it is used. */
@OptIn(ExperimentalTestApi::class)
@RunWith(AndroidJUnit4::class)
class ReaderAppTest {
    private val place = TestMail()
    private val app = createAndroidComposeRule<ComponentActivity>()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    private fun waitFor(matcher: SemanticsMatcher) = app.waitUntilAtLeastOneExists(matcher, SLOW)

    private fun inDialog(text: String) = app.onNode(hasText(text) and hasClickAction() and hasAnyAncestor(isDialog()))

    private fun tapMore(item: String) {
        waitFor(hasContentDescription("More"))
        app.onNodeWithContentDescription("More").performClick()
        waitFor(hasText(item))
        app.onNodeWithText(item).performScrollTo().performClick()
    }

    /** The reader of the conversation about [subject], over the list it is filed from. */
    private fun read(subject: String, role: FolderRole = FolderRole.INBOX): MailListViewModel {
        val mail = place.open(samples = 50u)
        val list = runBlocking { mail.list() }
        val reader = runBlocking { mail.readerOf(subject, role) }
        app.setContent { MerleTheme { ReaderScreen(reader, list, isLeft = false, { _, _ -> }) {} } }
        waitFor(hasText(subject))
        return list
    }

    private fun MailListViewModel.said(): String {
        app.waitUntil(SLOW) { uiState.value.notice != null }
        return uiState.value.notice!!.words.text(app.activity.resources).also { heard(uiState.value.notice!!) }
    }

    /** What the app starts meanwhile, which stays unstarted. */
    private fun starting(work: () -> Unit): Intent {
        val started = CopyOnWriteArrayList<Intent>()
        val monitor = object : Instrumentation.ActivityMonitor() {
            override fun onStartActivity(intent: Intent) = Instrumentation.ActivityResult(Activity.RESULT_CANCELED, null).also { started += intent }
        }
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        instrumentation.addMonitor(monitor)
        try {
            work()
            app.waitUntil(SLOW) { started.isNotEmpty() }
        } finally {
            instrumentation.removeMonitor(monitor)
        }
        return started.single()
    }

    @Test
    fun aFileOpensInItsOwnAppToReadOnly() {
        read("Invoice 218")
        waitFor(hasText("Invoice 218.pdf"))
        app.onNodeWithText("PDF, ", substring = true, useUnmergedTree = true).assertExists()
        val opened = starting { app.onNodeWithText("Invoice 218.pdf").performScrollTo().performClick() }
        assertEquals(Intent.ACTION_VIEW, opened.action)
        assertEquals("application/pdf", opened.type)
        assertEquals(Intent.FLAG_GRANT_READ_URI_PERMISSION, opened.flags and (Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION))
        val content = app.activity.contentResolver.openInputStream(opened.data!!)!!.use { it.readBytes() }
        assertEquals("%PDF", content.decodeToString(0, 4))

        val chooser = starting { app.onNodeWithContentDescription("Share Invoice 218.pdf").performScrollTo().performClick() }
        assertEquals(Intent.ACTION_CHOOSER, chooser.action)
        @Suppress("DEPRECATION") val shared = chooser.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)!!
        assertEquals(Intent.ACTION_SEND, shared.action)
        assertEquals(1, shared.clipData?.itemCount)

        val saved = starting { app.onNodeWithContentDescription("Save Invoice 218.pdf").performScrollTo().performClick() }
        assertEquals(Intent.ACTION_CREATE_DOCUMENT, saved.action)
        assertEquals("Invoice 218.pdf", saved.getStringExtra(Intent.EXTRA_TITLE))
    }

    @Test
    fun aProgramSaysWhyItDoesNotOpenAndADownloadCanBeStopped() {
        val message = runBlocking { place.open(samples = 50u).readerOf("Invoice 218").uiState.until { it.newest?.attachments?.isNotEmpty() == true } }
        val program = message.newest!!.run { copy(attachments = listOf(attachments.single().copy(name = "Setup.exe", opens = false, here = false))) }
        val id = FileId(program.id, program.attachments.single().id)
        val actions = mutableListOf<ReaderAction>()
        val state = message.copy(opened = mapOf(program.id to program))
        var shown by mutableStateOf(state)
        app.setContent { MerleTheme { ReaderContent(shown, actions::add) } }
        app.onNodeWithText("Setup.exe").performScrollTo().assert(!hasClickAction())
        app.onNodeWithText("A program, which Merle never opens", useUnmergedTree = true).assertExists()
        app.onNodeWithText("Not on this phone yet", useUnmergedTree = true).assertExists()
        shown = state.copy(files = mapOf(id to FileState.Getting(10u)))
        app.onNodeWithContentDescription("Stop getting Setup.exe").performScrollTo().performClick()
        assertEquals(listOf(ReaderAction.StopFile(program, program.attachments.single())), actions)
        app.onNodeWithContentDescription("Save Setup.exe").assertDoesNotExist()
    }

    @Test
    fun anInvitationIsAnsweredAndOpensInTheCalendar() {
        read("Sketch of the programme")
        waitFor(hasText("Studio 2"))
        app.onNodeWithText("Your answer goes to marek@example.org").assertExists()
        app.onNodeWithText("Programme.pdf").assertExists()
        val calendar = starting { app.onNodeWithText("Open in calendar").performSemanticsAction(SemanticsActions.OnClick) }
        assertEquals("text/calendar", calendar.type)
        app.onNode(hasText("Accept") and isToggleable()).performScrollTo().performClick()
        waitFor(hasText("You accepted", substring = true))
        app.onNode(hasText("Accept") and isToggleable()).assertIsOn()
    }

    @Test
    fun moreFilesTheConversationAndSaysSo() {
        val list = read("Invoice 218")
        tapMore("Move…")
        app.onNode(hasText("Inbox") and hasAnyAncestor(isDialog())).assertDoesNotExist()
        app.onNode(hasText("Archive") and hasClickAction()).performScrollTo().performClick()
        assertEquals("Moved to Archive", list.said())
        app.onAllNodesWithText("Move to").assertCountEquals(0)
    }

    @Test
    fun aConversationIsSnoozedUntilATimeOffered() {
        val list = read("Invoice 218")
        tapMore("Snooze…")
        waitFor(hasText("Tomorrow"))
        app.onNodeWithText("Tomorrow").performClick()
        val said = list.said()
        assertTrue(said, said.startsWith("Snoozed until ") && "8:00" in said)
    }

    @Test
    fun aConversationIsSnoozedUntilATimeOfOnesOwn() {
        val list = read("Invoice 218")
        tapMore("Snooze…")
        waitFor(hasText("Pick a date and time…"))
        app.onNodeWithText("Pick a date and time…").performScrollTo().performClick()
        inDialog("Next").performClick()
        inDialog("Snooze").performClick()
        val said = list.said()
        assertTrue(said, said.startsWith("Snoozed until ") && "8:00" in said)
    }

    @Test
    fun junkSaysSoAndComesOutOfJunk() {
        val list = read("Your parcel is waiting for a fee", FolderRole.JUNK)
        app.onNodeWithText("This looks like junk").assertExists()
        app.onNodeWithText("Images never load in junk mail.").assertExists()
        app.onNodeWithContentDescription("More").performClick()
        waitFor(hasText("Move…"))
        app.onNodeWithText("Snooze…").assertDoesNotExist()
        app.onNodeWithText("Unsubscribe…").assertDoesNotExist()
        app.onNode(hasText("Not junk") and hasAnyAncestor(isDialog())).performScrollTo().performClick()
        assertEquals("Moved to Inbox", list.said())
    }

    @Test
    fun leavingAListAsksFirst() {
        val list = read("Two proofs of the winter poster")
        tapMore("Unsubscribe…")
        waitFor(hasText("Unsubscribe from Atelier Vasseur?"))
        app.onNode(hasText("leave@vasseur.example", substring = true)).assertExists()
        inDialog("Cancel").performClick()
        app.onNodeWithText("Unsubscribe from Atelier Vasseur?").assertDoesNotExist()
        assertNull(list.uiState.value.notice)
        tapMore("Unsubscribe…")
        waitFor(hasText("Unsubscribe from Atelier Vasseur?"))
        inDialog("Send email").performClick()
        app.waitUntil(SLOW) { list.uiState.value.notice?.words == Words.Said("The unsubscribe email to leave@vasseur.example is on its way.") }
    }

    @Test
    fun anEmailPrintsThroughTheSystem() {
        read("Two proofs of the winter poster")
        waitFor(hasContentDescription("More"))
        tapMore("Print…")
        prints("Two proofs of the winter poster")
    }

    @Test
    fun anEncryptedEmailAsksBeforeItPrints() {
        read("Keys to the flat on rue Lepic")
        waitFor(hasText("Madame Roy", substring = true))
        tapMore("Print…")
        waitFor(hasText("Print “Keys to the flat on rue Lepic”?"))
        app.onNodeWithText("This message was encrypted. The paper won't be: anyone who finds it can read it.").assertExists()
        inDialog("Print").performClick()
        prints("Keys to the flat on rue Lepic")
    }

    @Test
    fun anEmailThatIsOnlySignedPrintsWithoutAsking() {
        read("New account number for the roof repair")
        tapMore("Print…")
        prints("New account number for the roof repair")
    }

    @Test
    fun anEmailThatStaysClosedPrintsWithoutAsking() {
        val state = runBlocking { place.open(samples = 50u).readerOf("Keys to the flat on rue Lepic").uiState.until { it.newest?.protection != null } }
        val closed = state.newest!!.run { copy(protection = protection!!.copy(facts = protection!!.facts.map { it.copy(tone = TrustTone.FAILED) })) }
        val actions = mutableListOf<ReaderAction>()
        app.setContent { MerleTheme { ReaderContent(state.copy(opened = mapOf(closed.id to closed)), actions::add) } }
        tapMore("Print…")
        app.waitForIdle()
        assertEquals(listOf<ReaderAction>(ReaderAction.Print(closed)), actions)
    }

    private fun prints(name: String) {
        val printing = app.runOnUiThread { app.activity.getSystemService(PrintManager::class.java) }
        fun job() = app.runOnUiThread { printing.printJobs.firstOrNull { it.info.label == name && !it.isCancelled } }
        app.waitUntil(SLOW) { job() != null }
        app.runOnUiThread { job()?.cancel() }
    }
}
