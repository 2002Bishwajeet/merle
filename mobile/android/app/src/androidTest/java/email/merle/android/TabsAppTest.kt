package email.merle.android

import androidx.activity.ComponentActivity
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isDialog
import androidx.compose.ui.test.isHeading
import androidx.compose.ui.test.isOn
import androidx.compose.ui.test.isToggleable
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.unit.dp
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.design.MerleTheme
import email.merle.android.tabs.PRIMARY
import email.merle.core.Chosen
import email.merle.core.ListAction
import email.merle.core.TabSettings
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

/** The Inbox's tabs as people change them. */
@OptIn(ExperimentalTestApi::class)
@RunWith(AndroidJUnit4::class)
class TabsAppTest {
    private val place = TestMail()
    private val app = createAndroidComposeRule<ComponentActivity>()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    private val mail by lazy { place.open(samples = 50u) }

    private fun row(tab: String) = hasContentDescription("$tab, ", substring = true)

    private fun field(name: String) = hasContentDescription("Add to $name") and hasSetTextAction()

    private fun inSheet(name: String) = hasText(name) and hasAnyAncestor(isDialog())

    private fun title(name: String) = hasText(name) and isHeading()

    private fun pressBack() = app.runOnUiThread { app.activity.onBackPressedDispatcher.onBackPressed() }

    private fun kept() = runBlocking { mail.read { it.tabSettings() } }.map(TabSettings::name)

    private fun top(tab: String) = app.onNode(row(tab)).fetchSemanticsNode().positionInRoot.y

    private fun moves(tab: String) = app.onNode(row(tab)).fetchSemanticsNode().config.getOrNull(SemanticsActions.CustomActions).orEmpty()

    @Before
    fun openTabs() {
        app.setContent { MerleTheme { MerleApp(mail) } }
        app.waitFor(title("Inbox"))
        app.onNodeWithContentDescription("Mailboxes").performClick()
        app.waitFor(hasText("Inbox tabs…"))
        app.onNodeWithText("Inbox tabs…").performScrollTo().performClick()
        app.waitFor(row("Forums"))
    }

    private fun name(name: String, then: String) {
        app.waitFor(hasSetTextAction() and hasAnyAncestor(isDialog()))
        app.onNode(hasSetTextAction() and hasAnyAncestor(isDialog())).performTextReplacement(name)
        app.waitUntilStill(app.onNode(inSheet(then)))
        app.onNode(inSheet(then)).performClick()
    }

    private fun addChoir() {
        app.onNodeWithText("Add a tab").performClick()
        name("Choir", then = "Add")
        app.waitFor(hasText("Nothing in your Inbox matches yet."))
    }

    @Test
    fun aTabIsDraggedToItsPlaceAndTheRestIsMovedByTalkBack() {
        app.onNodeWithText("What no tab takes stays in Primary.", substring = true).assertIsDisplayed()
        app.onNodeWithContentDescription("Hide Primary").assertDoesNotExist()
        val distance = top("Forums") - top("Updates")
        app.onNode(row("Updates")).performTouchInput {
            down(Offset(28.dp.toPx(), centerY))
            repeat(20) { moveBy(Offset(0f, distance / 20)) }
            up()
        }
        app.waitUntil(SLOW) { kept()[1] != "Updates" }
        assertEquals(listOf("Primary", "Promotions", "Social", "Forums", "Updates"), kept())
        app.waitUntil(SLOW) { top("Updates") > top("Forums") }

        assertEquals(emptyList<String>(), moves("Primary").map { it.label })
        assertEquals(listOf("Move down"), moves("Promotions").map { it.label })
        assertEquals(listOf("Move up", "Move down"), moves("Social").map { it.label })
        assertEquals(listOf("Move up"), moves("Updates").map { it.label })
        app.runOnUiThread { moves("Updates").single().action() }
        app.waitUntil(SLOW) { kept() == listOf("Primary", "Promotions", "Social", "Updates", "Forums") }
    }

    @Test
    fun aTabStaysWhereItIsDraggedWhileMailComesAndGoes() {
        val distance = top("Forums") - top("Updates")
        app.onNode(row("Updates")).performTouchInput {
            down(Offset(28.dp.toPx(), centerY))
            repeat(20) { moveBy(Offset(0f, distance / 20)) }
        }
        app.waitUntil(SLOW) { top("Updates") > top("Forums") }
        fun primary() = app.onNode(row("Primary")).fetchSemanticsNode().config[SemanticsProperties.ContentDescription]
        val before = primary()
        runBlocking {
            val inbox = mail.inbox()
            mail.act(listOf(Chosen(inbox, mail.read { it.conversations(inbox, PRIMARY).first().id })), ListAction.Archive)
        }
        app.waitUntil(SLOW) { primary() != before }
        assertTrue(top("Updates") > top("Forums"))
        app.onNode(row("Updates")).performTouchInput { up() }
        app.waitUntil(SLOW) { kept().last() == "Updates" }
    }

    @Test
    fun aHiddenTabSaysWhereItsMailIsAndLeavesTheStrip() {
        app.onNodeWithContentDescription("Hide Social").performClick()
        app.waitFor(hasContentDescription("Show Social"))
        app.onNode(row("Social") and hasContentDescription("Hidden, its mail is in Primary", substring = true)).assertIsDisplayed()
        pressBack()
        app.waitFor(hasText("Promotions"))
        app.waitUntilDoesNotExist(hasText("Social"), SLOW)
    }

    @Test
    fun aTabIsMadeGetsRulesAndIsDeleted() {
        app.onNodeWithText("Add a tab").performClick()
        name("updates", then = "Add")
        app.waitFor(hasText("There is a tab called Updates already."))
        name("Choir", then = "Add")
        app.waitFor(hasText("A message comes here when any of these is true."))

        app.onNode(field("From")).performTextInput("nora@example.org")
        app.waitFor(hasText("1 message in your Inbox belongs here"))
        app.onNode(field("From")).performImeAction()
        app.waitFor(hasContentDescription("Remove Nora Lindqvist"))
        app.onNode(field("Subject has")).performScrollTo().performTextInput("invoice")
        app.waitFor(hasText("2 messages in your Inbox belong here"))
        // Leaving the field keeps it as well.
        app.onNode(field("Mailing list")).performScrollTo().performTextInput("choeur.example.org")
        app.onNode(field("Mailing list")).performImeAction()
        app.waitFor(hasContentDescription("Remove invoice"))
        app.onNodeWithContentDescription("Remove invoice").performScrollTo().performClick()
        app.waitUntilDoesNotExist(hasContentDescription("Remove invoice"), SLOW)
        app.waitFor(hasContentDescription("Remove choeur.example.org"))

        app.onNodeWithContentDescription("Rename Choir").performScrollTo().performClick()
        name("Chorus", then = "Rename")
        app.waitFor(title("Chorus"))
        pressBack()
        app.waitFor(row("Chorus"))
        app.waitFor(row("Chorus") and hasContentDescription("A sender, a mailing list", substring = true))

        app.onNode(row("Chorus")).performClick()
        app.waitFor(hasText("Delete tab…"))
        app.onNodeWithText("Delete tab…").performScrollTo().performClick()
        app.waitFor(hasText("Its messages go to the next tab that takes them, or back to Primary."))
        app.onNodeWithText("Delete tab").performClick()
        app.waitFor(hasText("“Chorus” deleted"))
        app.waitUntilDoesNotExist(row("Chorus"), SLOW)
        app.onNodeWithText("Undo").performClick()
        app.waitFor(row("Chorus"))
    }

    @Test
    fun aRuleStillBeingTypedIsKeptByGoingBack() {
        addChoir()
        app.onNode(field("Subject has")).performTextInput("rehearsal")
        pressBack()
        app.waitFor(row("Choir") and hasContentDescription("A word", substring = true))
        app.onNode(row("Choir")).performClick()
        app.waitFor(hasContentDescription("Remove rehearsal"))
    }

    @Test
    fun aTabLeadsToItsMail() {
        app.onNode(row("Updates")).performClick()
        app.waitFor(hasText("Receipts, bookings, codes and notices") and !hasContentDescription("Updates", substring = true))
        app.onNodeWithText("Delete tab…").assertDoesNotExist()
        app.onNode(field("From")).assertDoesNotExist()
        app.onNode(isToggleable()).assertIsOn().performClick()
        app.waitUntil(SLOW) { runCatching { app.onNode(isToggleable()).assertIsOff() }.isSuccess }
        app.onNodeWithText("in your Inbox belong", substring = true).performClick()
        app.waitFor(hasContentDescription("Invoice 218", substring = true))
        app.waitFor(hasText("Updates") and isOn())
        assertTrue(runBlocking { mail.read { it.tabSettings() } }.none { it.id == "updates" && it.learns })
    }
}
