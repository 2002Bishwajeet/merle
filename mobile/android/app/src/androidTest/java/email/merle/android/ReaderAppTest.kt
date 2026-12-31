package email.merle.android

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.content.res.Configuration
import android.print.PrintJob
import android.print.PrintManager
import androidx.activity.ComponentActivity
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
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
import email.merle.core.UnsubscribeOffer
import email.merle.core.UnsubscribeWay
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

/** What can be done with an email in the reader, as it is used. */
@OptIn(ExperimentalTestApi::class)
@RunWith(AndroidJUnit4::class)
class ReaderAppTest {
    private val place = TestMail()
    private val app = createAndroidComposeRule<ComponentActivity>()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    /** Whether the reader is on its way out, as after Back. */
    private var isLeft by mutableStateOf(false)

    private fun inDialog(text: String) = app.onNode(hasText(text) and hasClickAction() and hasAnyAncestor(isDialog()))

    private fun tapMore(item: String) {
        app.waitFor(hasContentDescription("More"))
        app.onNodeWithContentDescription("More").performClick()
        app.waitFor(hasText(item))
        app.onNodeWithText(item).performScrollTo().performClick()
    }

    /** The reader of the conversation about [subject], over the list it is filed from. */
    private fun read(subject: String, role: FolderRole = FolderRole.INBOX): MailListViewModel {
        val mail = place.open(samples = 50u)
        val list = runBlocking { mail.list() }
        val reader = runBlocking { mail.readerOf(subject, role) }
        app.setContent { MerleTheme { ReaderScreen(reader, list, isLeft, { _, _ -> }) {} } }
        app.waitFor(hasText(subject))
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
        app.waitFor(hasText("Invoice 218.pdf"))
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
        val program = message.newest!!.run { copy(attachments = attachments.single().let { listOf(it.copy(name = "Setup.exe", opens = false, here = false), it.copy(id = it.id + 1u, name = "README", size = 2_000u)) }) }
        val id = FileId(program.id, program.attachments.first().id)
        val actions = mutableListOf<ReaderAction>()
        val state = message.copy(opened = mapOf(program.id to program))
        var shown by mutableStateOf(state)
        app.setContent { MerleTheme { ReaderContent(shown, actions::add) } }
        app.onNodeWithText("Setup.exe").performScrollTo().assert(!hasClickAction())
        app.onNodeWithText("This is a program, so Merle doesn't open it.", useUnmergedTree = true).assertExists()
        app.onNodeWithText("Not on this phone yet", useUnmergedTree = true).assertExists()
        app.onNodeWithText("EXE, ", substring = true, useUnmergedTree = true).assertExists()
        app.onNodeWithText("File, 2", substring = true, useUnmergedTree = true).assertExists()
        shown = state.copy(files = mapOf(id to FileState.Getting(10u)))
        app.onNodeWithContentDescription("Stop getting Setup.exe").performScrollTo().performClick()
        assertEquals(listOf(ReaderAction.StopFile(program, program.attachments.first())), actions)
        app.onNodeWithContentDescription("Save Setup.exe").assertDoesNotExist()
    }

    @Test
    fun anInvitationIsAnsweredAndOpensInTheCalendar() {
        read("Sketch of the programme")
        app.waitFor(hasText("Studio 2"))
        app.onNodeWithText("Your answer goes to marek@example.org").assertExists()
        app.onNodeWithText("Programme.pdf").assertExists()
        val calendar = starting { app.onNodeWithText("Open in calendar").performSemanticsAction(SemanticsActions.OnClick) }
        assertEquals("text/calendar", calendar.type)
        app.onNode(hasText("Accept") and isToggleable()).performScrollTo().performClick()
        app.waitFor(hasText("You accepted", substring = true))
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
        app.waitFor(hasText("Tomorrow"))
        app.onNodeWithText("Tomorrow").performClick()
        val said = list.said()
        assertTrue(said, said.startsWith("Snoozed until ") && "8:00" in said)
    }

    @Test
    fun aConversationIsSnoozedUntilATimeOfOnesOwn() {
        val list = read("Invoice 218")
        tapMore("Snooze…")
        app.waitFor(hasText("Pick a date and time…"))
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
        app.waitFor(hasText("Move…"))
        app.onNodeWithText("Snooze…").assertDoesNotExist()
        app.onNodeWithText("Unsubscribe…").assertDoesNotExist()
        app.onNode(hasText("Not junk") and hasAnyAncestor(isDialog())).performScrollTo().performClick()
        assertEquals("Moved to Inbox", list.said())
    }

    @Test
    fun leavingAListAsksFirst() {
        val list = read("Two proofs of the winter poster")
        tapMore("Unsubscribe…")
        app.waitFor(hasText("Unsubscribe from Atelier Vasseur?"))
        app.onNode(hasText("leave@vasseur.example", substring = true)).assertExists()
        inDialog("Cancel").performClick()
        app.onNodeWithText("Unsubscribe from Atelier Vasseur?").assertDoesNotExist()
        assertNull(list.uiState.value.notice)
        tapMore("Unsubscribe…")
        app.waitFor(hasText("Unsubscribe from Atelier Vasseur?"))
        inDialog("Send email").performClick()
        app.waitUntil(SLOW) { list.uiState.value.notice?.words == Words.Said("The unsubscribe email to leave@vasseur.example is on its way.") }
    }

    @Test
    fun anEmailPrintsThroughTheSystem() {
        read("Two proofs of the winter poster")
        app.waitFor(hasContentDescription("More"))
        tapMore("Print…")
        prints("Two proofs of the winter poster")
    }

    @Test
    fun anEncryptedEmailAsksBeforeItPrints() {
        read("Keys to the flat on rue Lepic")
        app.waitFor(hasText("Madame Roy", substring = true))
        tapMore("Print…")
        app.waitFor(hasText("Print “Keys to the flat on rue Lepic”?"))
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
        val closed = state.newest!!.run { copy(decrypted = false) }
        val actions = mutableListOf<ReaderAction>()
        app.setContent { MerleTheme { ReaderContent(state.copy(opened = mapOf(closed.id to closed)), actions::add) } }
        tapMore("Print…")
        app.waitForIdle()
        assertEquals(listOf<ReaderAction>(ReaderAction.Print(closed)), actions)
    }

    @Test
    fun anEmailThatIsLeftWhileItsPageIsMadeDoesNotPrint() {
        read("Two proofs of the winter poster")
        app.waitFor(hasContentDescription("More"))
        app.onNodeWithContentDescription("More").performClick()
        app.waitFor(hasText("Print…"))
        // What makes the page has only begun.
        app.mainClock.autoAdvance = false
        app.onNodeWithText("Print…").performSemanticsAction(SemanticsActions.OnClick)
        repeat(2) { app.mainClock.advanceTimeByFrame() }
        isLeft = true
        app.mainClock.autoAdvance = true
        app.waitForIdle()
        // Its page would be drawn by now.
        Thread.sleep(3_000)
        assertNull(printJob("Two proofs of the winter poster"))
    }

    /** What a sheet or a dialog shows goes by the activity's size of text, which the activities of later tests share. */
    private fun textSize(scale: Float) = app.runOnUiThread {
        app.activity.resources.run { @Suppress("DEPRECATION") updateConfiguration(Configuration(configuration).apply { fontScale = scale }, displayMetrics) }
    }

    @After
    fun textIsAsItWas() = textSize(1f)

    @Test
    fun theLargestTextIsNotCutOff() {
        val state = runBlocking { place.open(samples = 50u).readerOf("Sketch of the programme").uiState.until { it.newest?.invitation != null } }
        // Longer than the screen.
        val explains = "An email to leave@vasseur.example takes you off the list. ".repeat(12).trim()
        val message = state.newest!!.run {
            val offer = UnsubscribeOffer(UnsubscribeWay.Mail("leave@vasseur.example"), explains, "Send email")
            copy(sender = sender.copy(name = "Atelier Vasseur et fils ".repeat(15).trim()), subject = "The programme of the winter ".repeat(12).trim(), unsubscribe = offer, decrypted = true, correspondents = 3u, attachments = attachments.map { it.copy(opens = false, here = false) })
        }
        textSize(2f)
        app.setContent { LargestText { ReaderContent(state.copy(opened = mapOf(message.id to message))) {} } }
        val invitation = message.invitation!!
        for (text in listOfNotNull(invitation.title, invitation.place, invitation.people, "Accept", "Maybe", "Decline", invitation.answers, "Open in calendar")) app.assertIsNotCutOff(text)
        for (text in listOf(message.attachments.single().name, "Not on this phone yet", "This is a program, so Merle doesn't open it.")) app.assertIsNotCutOff(text)

        fun openMore() {
            app.onNodeWithContentDescription("More").performClick()
            app.waitFor(hasText("Forward"))
        }
        openMore()
        for (text in listOf("Reply all", "Forward", "Snooze…", "Move…", "Mark unread", "Unsubscribe…", "Junk", "Print…")) app.assertIsNotCutOff(text)
        app.onNodeWithText("Snooze…").performScrollTo().performClick()
        app.waitFor(hasText("Tomorrow"))
        for (text in listOf("Snooze until…", "Tomorrow", "Pick a date and time…")) app.assertIsNotCutOff(text)
        app.onNodeWithText("Tomorrow").performScrollTo().performClick()

        val questions = listOf(
            Triple("Unsubscribe…", explains, "Send email"),
            Triple("Print…", "This message was encrypted. The paper won't be: anyone who finds it can read it.", "Print"),
        )
        for ((asks, text, button) in questions) {
            openMore()
            app.onNodeWithText(asks).performScrollTo().performClick()
            app.waitFor(hasText(text))
            assertEquals(2f, app.onNodeWithText(text).fetchSemanticsNode().layoutInfo.density.fontScale)
            app.assertIsNotCutOff(text)
            app.onNodeWithText(text).assertIsDisplayed()
            inDialog(button).assertIsDisplayed()
            inDialog("Cancel").assertIsDisplayed().performClick()
        }
    }

    private fun printJob(name: String): PrintJob? = app.runOnUiThread {
        app.activity.getSystemService(PrintManager::class.java).printJobs.firstOrNull { it.info.label == name && !it.isCancelled }
    }

    private fun prints(name: String) {
        app.waitUntil(SLOW) { printJob(name) != null }
        app.runOnUiThread { printJob(name)?.cancel() }
    }
}
