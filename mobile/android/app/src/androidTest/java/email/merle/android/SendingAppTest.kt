package email.merle.android

import androidx.activity.ComponentActivity
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isDialog
import androidx.compose.ui.test.isHeading
import androidx.compose.ui.test.isSelectable
import androidx.compose.ui.test.isToggleable
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.compose.ComposeAction
import email.merle.android.compose.ComposeContent
import email.merle.android.compose.ComposeUiState
import email.merle.android.compose.EncryptionSheet
import email.merle.android.compose.Letter
import email.merle.android.compose.Recipients
import email.merle.android.data.Notice
import email.merle.android.data.Words
import email.merle.android.design.MerleTheme
import email.merle.android.design.SendLaterMenu
import email.merle.android.design.TimeSheet
import email.merle.android.design.dayHeading
import email.merle.android.design.timeHeading
import email.merle.android.design.timeOf
import email.merle.android.list.MailListAction
import email.merle.android.list.MailListContent
import email.merle.android.list.MailListUiState
import email.merle.android.list.Place
import email.merle.android.navigation.Countdown
import email.merle.android.session.Link
import email.merle.core.DraftState
import email.merle.core.KeyState
import email.merle.core.Leaving
import email.merle.core.Person
import email.merle.core.Recipient
import email.merle.core.RecipientKey
import email.merle.core.RichText
import email.merle.core.ScheduledGroup
import email.merle.core.SenderKey
import email.merle.core.SnoozeTime
import email.merle.core.ThreadSummary
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

/** Who can read a message, when it goes, and taking it back, as people do it in the app. */
@OptIn(ExperimentalTestApi::class)
@RunWith(AndroidJUnit4::class)
class SendingAppTest {
    private val place = TestMail()
    private val app = createAndroidComposeRule<ComponentActivity>()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    private fun row(name: String) = hasContentDescription(name, substring = true)

    private fun field(name: String) = SemanticsMatcher.expectValue(SemanticsProperties.HintText, name)

    private fun title(name: String) = hasText(name) and isHeading()

    private fun tap(name: String) = app.onNodeWithContentDescription(name).performClick()

    private fun choose(name: String) {
        app.waitFor(hasText(name) and hasClickAction())
        app.onNode(hasText(name) and hasClickAction()).performClick()
    }

    /** One of those beside the list. */
    private fun mailbox(name: String) = hasText(name) and isSelectable()

    private fun openMailbox(name: String, from: String) {
        app.waitFor(title(from))
        tap("Mailboxes")
        app.waitFor(mailbox(name))
        app.onNode(mailbox(name)).performScrollTo().performClick()
        app.waitFor(title(name))
    }

    private fun compose(to: String, subject: String) {
        app.waitFor(hasContentDescription("Compose"))
        tap("Compose")
        app.waitFor(field("Message"))
        for (address in to.split(", ")) {
            app.onNode(field("To")).performTextInput(address)
            app.onNode(field("To")).performImeAction()
        }
        app.onNode(field("Subject")).performTextInput(subject)
        app.onNode(field("Message")).performTextInput("I will be there.")
    }

    private fun hold(name: String, choice: String) {
        app.waitFor(row(name))
        app.onNode(row(name)).performTouchInput { longClick() }
        choose(choice)
    }

    /** Why a message isn't encrypted, and the way to a key for the one who lacks it. The made-up keys ask nobody. */
    @Test
    fun whoAMessageIsEncryptedTo() {
        val mail = place.open(samples = 50u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        compose("ines@example.org, Paola Conti <paola@example.net>", "Lisbon")
        choose("Not encrypted")
        app.waitFor(hasText("Paola has none that Merle knows.", substring = true))
        app.waitFor(hasText("Has a key"))
        app.onNode(hasText("No key")).assertExists()
        app.onNodeWithText("Merle asks example.net, then keys.openpgp.org. Both see the address.").assertExists()
        choose("Look for Paola's key")
        app.waitFor(hasText("Key not in use"))
        choose("Review key")
        app.waitFor(hasText("Is this Paola Conti's key?"))
        app.onNodeWithText("Use without checking").performScrollTo().performClick()
        // As on the desktop, a message that can be encrypted is, unless that is turned off.
        app.waitFor(title("Encrypted"))
        app.onNodeWithText("Only the people it goes to can read it.").assertExists()
        app.onNode(isToggleable()).performScrollTo().performClick()
        app.waitFor(title("Not encrypted"))
        app.onNodeWithText("Everyone has a key, so Merle can encrypt it.").assertExists()
        app.onNode(isToggleable()).performClick()
        app.waitFor(title("Encrypted"))
    }

    @Test
    fun aMessageWaitsForItsTimeAndIsADraftAgainOnceItIsOpened() {
        val mail = place.open(samples = 50u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        compose("nora@example.org", "Lisbon in March")
        tap("Send later")
        choose("Tomorrow")
        app.waitFor(hasText("Scheduled for ", substring = true))
        // Right away it can be undone, and nothing needs saying.
        choose("Undo")
        app.waitFor(field("Message"))
        val notice = hasText("It won't be sent until you send or schedule it again.")
        app.onNode(notice).assertDoesNotExist()
        tap("Send later")
        app.waitFor(hasText("If Merle is closed then, it can go out later: when Merle is next opened at the latest."))
        choose("Next week")

        openMailbox("Scheduled", from = "Inbox")
        app.onNodeWithText("1 waiting").assertIsDisplayed()
        hold("Lisbon in March", "Change time")
        choose("Tomorrow")
        app.waitFor(hasText("Tomorrow, ", substring = true) and isHeading())

        app.onNode(row("Lisbon in March")).performClick()
        app.waitFor(notice)
        tap("Close")
        app.waitFor(hasText("Nothing due to leave."))
        openMailbox("Drafts", from = "Scheduled")
        app.waitFor(row("Lisbon in March"))
        // With nothing in it, the mailbox isn't there.
        tap("Mailboxes")
        app.waitFor(mailbox("Archive"))
        app.onNodeWithText("Scheduled").assertDoesNotExist()
    }

    @Test
    fun undoOpensTheMessageAgainAndSendNowSendsIt() {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            runBlocking {
                mail.signIn("bea@example.org", "secret", server.servers)
                mail.read { it.setUndoSeconds(30u) }
            }
            app.setContent { MerleTheme { MerleApp(mail) } }
            app.waitFor(title("Inbox"))
            compose("ada@example.org", "Thursday")
            app.onNodeWithText("Send").performClick()
            // TalkBack hears "Sending", not every second.
            app.waitFor(hasContentDescription("Sending"))
            choose("Undo")
            app.waitFor(field("Message"))
            app.onNode(field("Message")).assertTextEquals("I will be there.")
            assertEquals("nothing waits to go out any more", 0uL, runBlocking { mail.read { it.sendUndoableNow() } })
            tap("Send later")
            choose("Tomorrow")

            openMailbox("Scheduled", from = "Inbox")
            hold("Thursday", "Send now")
            app.waitFor(hasText("Sent"))
            app.waitUntilDoesNotExist(row("Thursday"), SLOW)
            assertTrue("I will be there." in server.sent.single())
        }
    }

    @Test
    fun aScheduledMessageIsDeletedOnceThatIsAgreedTo() {
        val mail = place.open(samples = 50u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        compose("nora@example.org", "Lisbon in March")
        tap("Send later")
        choose("Next week")
        openMailbox("Scheduled", from = "Inbox")
        hold("Lisbon in March", "Delete")
        app.waitFor(hasText("It won't be sent, and it is deleted here and from the server's Drafts."))
        choose("Cancel")
        app.onNode(row("Lisbon in March")).assertIsDisplayed()
        hold("Lisbon in March", "Delete")
        choose("Delete message")
        app.waitFor(hasText("Message deleted"))
        app.waitFor(hasText("Nothing due to leave."))
    }

    @Test
    fun aMessageOnItsWayIsNotSentAgainOrChanged() {
        val state = runBlocking { place.open(samples = 20u).writing().uiState.value }.copy(people = mapOf(Recipients.To to listOf(Person("Nora", "nora@example.org", "N", 0u))))
        var isSending by mutableStateOf(false)
        app.setContent { MerleTheme { ComposeContent(state.copy(isSending = isSending), Recipients.entries.associateWith { TextFieldState() }, TextFieldState(), Letter(RichText("", emptyList()))) {} } }
        val fields = listOf("To", "Subject", "Message").map(::field)
        fun isEditable(isEditable: Boolean) = SemanticsMatcher.expectValue(SemanticsProperties.IsEditable, isEditable)
        val buttons = listOf(hasText("Send"), hasText("Not encrypted")) + listOf("Send later", "Remove Nora", "Attach", "Formatting").map(::hasContentDescription)
        fields.forEach { app.onNode(it).assert(isEditable(true)) }
        buttons.forEach { app.onNode(it).assertIsEnabled() }
        app.runOnIdle { isSending = true }
        fields.forEach { app.onNode(it).assert(isEditable(false)) }
        buttons.forEach { app.onNode(it).assertIsNotEnabled() }
    }

    /** What else there is to say about another message, over the one being written. */
    @Test
    fun whatInterruptsAMessageIsAnsweredAndTheMessageIsStillThere() {
        val mail = place.open(samples = 50u)
        app.setContent { MerleTheme { MerleApp(mail) } }
        compose("nora@example.org", "Lisbon")
        mail.tell(Notice(Words.Own(R.string.wont_be_sent, Words.Said("Porto")), interrupts = true))
        val said = hasText("“Porto” won't be sent. It's in Drafts.") and hasAnyAncestor(isDialog())
        app.waitFor(said)
        choose("OK")
        app.waitUntilDoesNotExist(said, SLOW)
        app.onNode(field("Message")).assertTextEquals("I will be there.")
    }

    @Test
    fun aTimeThatHasPassedIsRefusedWhereItIsPicked() {
        val soon = Instant.now().plusSeconds(3_600)
        // The first passed while the sheet was open.
        val times = ArrayDeque(listOf(listOf(SnoozeTime("Later today", Instant.now().minusSeconds(1))), listOf(SnoozeTime("Tomorrow", soon))))
        var chosen: Instant? = null
        app.setContent { MerleTheme { TimeSheet("Send later", "Send later", R.drawable.ic_calendar_clock, {}, toCome = { times.removeFirst() }) { chosen = it } } }
        choose("Later today")
        app.waitFor(hasText("Pick a time that hasn't passed yet."))
        assertEquals(null, chosen)
        choose("Tomorrow")
        assertEquals(soon, app.runOnIdle { chosen })
    }

    @Test
    fun anyTimeCanBePicked() {
        var chosen: Instant? = null
        app.setContent { MerleTheme { SendLaterMenu(true, {}) { chosen = it } } }
        choose("Pick a date and time…")
        choose("Next")
        app.onNode(hasText("Send later") and hasClickAction()).assertIsEnabled().performClick()
        val tomorrow = LocalDate.now().plusDays(1).atTime(8, 0).atZone(ZoneId.systemDefault()).toInstant()
        assertEquals(tomorrow, app.runOnIdle { chosen })
    }

    @Test
    fun theTimeToUndoIsCountedDownWithoutTellingTalkBack() {
        var leaves by mutableStateOf(Instant.now().plusSeconds(3_600))
        app.setContent { MerleTheme { Countdown(Notice(Words.Own(R.string.sending), draft = 7uL, leaves = leaves), leaves) {} } }
        app.onNodeWithContentDescription("Sending").assertIsDisplayed()
        app.onNodeWithText("Undo").assertExists()
        app.runOnIdle { leaves = Instant.now().plusSeconds(1) }
        app.waitUntilDoesNotExist(hasText("Undo"), SLOW)
        assertTrue(Instant.now() >= leaves)
        app.onNodeWithContentDescription("Sending").assertIsDisplayed()
    }

    private fun message(id: ULong, subject: String) = ThreadSummary(id, Person("Nora", "nora@example.org", "N", 0u), subject, null, "", false, 1uL, false, false)

    @Test
    fun whatIsOnItsWayCannotBeChanged() {
        val inbox = runBlocking { place.open(samples = 20u).read { it.folders() } }
        val state = MailListUiState(
            folders = inbox, folder = inbox.first(), isRead = true, place = Place.SCHEDULED,
            scheduled = listOf(ScheduledGroup(Leaving.OnItsWay, listOf(message(1uL, "Lisbon"))), ScheduledGroup(Leaving.WhenOnline, listOf(message(2uL, "Porto")))),
        )
        val actions = mutableListOf<MailListAction>()
        app.setContent { MerleTheme { MailListContent(state, sessionOf(emptyList(), Link.InStep), onAction = actions::add) } }
        app.onNodeWithText("Sending").assertIsDisplayed()
        app.onNodeWithText("Goes out once the server is reachable").assertIsDisplayed()
        app.onNode(row("Lisbon")).assertIsNotEnabled().performTouchInput { longClick() }
        app.onNodeWithText("Send now").assertDoesNotExist()
        fun choicesOf(name: String) = app.onNode(row(name)).fetchSemanticsNode().config.getOrNull(SemanticsActions.CustomActions).orEmpty().map { it.label }
        assertTrue(choicesOf("Lisbon").isEmpty())
        // TalkBack has them without holding the row.
        assertEquals(listOf("Send now", "Change time", "Delete"), choicesOf("Porto"))
        app.onNode(row("Porto")).performClick()
        assertEquals(listOf<MailListAction>(MailListAction.OpenDraft(2uL)), app.runOnIdle { actions })
    }

    /** The notice above says it too, with the way to sign in again. */
    @Test
    fun whatWaitsWithoutAPasswordSaysThatItDoes() {
        val (accounts, inbox) = runBlocking { place.open(samples = 20u).read { it.accounts() to it.folders() } }
        val state = MailListUiState(accounts, accounts.single().id, inbox, folder = inbox.first(), isRead = true, place = Place.SCHEDULED, scheduled = listOf(ScheduledGroup(Leaving.WhenOnline, listOf(message(2uL, "Porto")))))
        val reason = "This phone no longer has the password of bea@example.org."
        app.setContent { MerleTheme { MailListContent(state, sessionOf(accounts, Link.NoPassword(Words.Said(reason)))) {} } }
        app.onAllNodesWithText(reason).assertCountEquals(2)
        app.onNodeWithText("Goes out once the server is reachable").assertDoesNotExist()
    }

    @Test
    fun aTimeToComeIsHeadedByItsDay() {
        val zone = ZoneId.systemDefault()
        val morning = { days: Long -> LocalDate.now().plusDays(days).atTime(8, 0).atZone(zone).toInstant() }
        app.setContent {
            MerleTheme {
                assertEquals("Tomorrow, ${timeOf(morning(1))}", timeHeading(morning(1)))
                assertEquals("${dayHeading(LocalDate.now().plusDays(3))}, ${timeOf(morning(3))}", timeHeading(morning(3)))
                Text("done")
            }
        }
        app.onNodeWithText("done").assertExists()
    }

    @After
    fun textIsAsItWas() = app.textSize(1f)

    @Test
    fun theLargestTextShowsWhenAMessageGoesInFull() {
        val inbox = runBlocking { place.open(samples = 20u).read { it.folders() } }
        val time = LocalDate.now().plusDays(1).atTime(8, 0).atZone(ZoneId.systemDefault()).toInstant()
        val groups = listOf(ScheduledGroup(Leaving.WhenOnline, listOf(message(1uL, "Porto"))), ScheduledGroup(Leaving.At(time), listOf(message(2uL, "Lisbon"))))
        val list = MailListUiState(folders = inbox, folder = inbox.first(), isRead = true, place = Place.SCHEDULED, scheduled = groups)
        var shown by mutableIntStateOf(0)
        var heading = ""
        app.textSize(2f)
        app.setContent {
            LargestText {
                heading = timeHeading(time)
                when (shown) {
                    0 -> Countdown(Notice(Words.Own(R.string.sending), draft = 7uL, leaves = time), time) {}
                    1 -> MailListContent(list, sessionOf(emptyList(), Link.InStep)) {}
                    else -> SendLaterMenu(true, {}) {}
                }
            }
        }
        app.assertIsNotCutOff("Undo")
        // It speaks for the seconds, so its text can't be read: it ends before Undo, and Undo on the screen.
        val sending = app.onNodeWithContentDescription("Sending").assertIsDisplayed().fetchSemanticsNode().boundsInRoot
        val undo = app.onNodeWithText("Undo").fetchSemanticsNode().boundsInRoot
        assertTrue("$sending $undo", sending.left >= 0 && (sending.right <= undo.left || sending.bottom <= undo.top))

        app.runOnIdle { shown = 1 }
        for (text in listOf("When online", "Goes out once the server is reachable", heading, "Porto", "Lisbon")) app.assertIsNotCutOff(text)
        app.runOnIdle { shown = 2 }
        app.waitFor(hasText("Tomorrow"))
        val note = "If Merle is closed then, it can go out later: when Merle is next opened at the latest."
        assertEquals(2f, app.onNodeWithText(note).fetchSemanticsNode().layoutInfo.density.fontScale)
        app.assertIsNotCutOff(note)
        app.onNodeWithText(note).performScrollTo().assertIsDisplayed()
    }

    @Test
    fun theLargestTextShowsWhoHasAKeyInFull() {
        val draft = DraftState(encrypted = false, canEncrypt = false, encryption = "Theodora has none that Merle knows.", notes = emptyList(), problem = null, files = emptyList(), blank = true, saved = null)
        val key = SenderKey("Paola Conti", "paola@example.net", "00", listOf("0000"), KeyState.NOT_CHECKED, null)
        fun recipient(name: String, key: RecipientKey) = Recipient(Person(name, "$name@example.org", "N", 0u), name, key)
        val recipients = listOf(
            recipient("Theodora", RecipientKey.Missing("example.org")),
            recipient("Paola", RecipientKey.NotInUse(key)),
            recipient("Ines", RecipientKey.Unusable("expired on 3 December")),
        )
        var state by mutableStateOf(ComposeUiState(state = draft, recipients = recipients))
        val actions = mutableListOf<ComposeAction>()
        app.textSize(2f)
        app.setContent { LargestText { EncryptionSheet(state, draft, {}, actions::add) } }
        for (text in listOf("Theodora has none that Merle knows.", "No key", "Look for Theodora's key", "Merle asks example.org, then keys.openpgp.org. Both see the address.", "Key not in use", "The key expired on 3 December")) {
            app.assertIsNotCutOff(text)
        }
        app.runOnIdle { state = state.copy(searched = setOf("Theodora@example.org"), unfound = mapOf("Theodora@example.org" to Words.Said("No key found."))) }
        app.assertIsNotCutOff("Looking for Theodora's key")
        app.assertIsNotCutOff("No key found.")
        assertEquals(listOf<ComposeAction>(ComposeAction.CheckKeys), app.runOnIdle { actions })
    }
}
