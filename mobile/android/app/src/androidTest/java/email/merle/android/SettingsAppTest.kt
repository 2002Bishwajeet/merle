package email.merle.android

import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import androidx.activity.ComponentActivity
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertIsNotSelected
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isDialog
import androidx.compose.ui.test.isHeading
import androidx.compose.ui.test.isToggleable
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextReplacement
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.account.AccountContent
import email.merle.android.account.AccountUiState
import email.merle.android.account.AccountUiState.Connection
import email.merle.android.account.ServersContent
import email.merle.android.account.ServersUiState
import email.merle.android.data.Words
import email.merle.android.data.usualLooks
import email.merle.android.design.MerleTheme
import email.merle.android.design.colorsOf
import email.merle.android.list.RowAction
import email.merle.android.list.Swipes
import email.merle.android.list.swipes
import email.merle.android.notifications.NotificationsAction
import email.merle.android.notifications.NotificationsContent
import email.merle.android.notifications.NotificationsUiState
import email.merle.android.settings.AboutScreen
import email.merle.android.settings.AppearanceContent
import email.merle.android.settings.InboxSettingsContent
import email.merle.android.settings.SettingsContent
import email.merle.android.settings.SettingsUiState
import email.merle.android.signin.SignInFields
import email.merle.core.Accent
import email.merle.core.AccountNotices
import email.merle.core.Appearance
import email.merle.core.Density
import email.merle.core.Looks
import email.merle.core.MailStore
import email.merle.core.NoticeSettings
import email.merle.core.NotifyMail
import email.merle.core.NotifyShows
import email.merle.core.version
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

/** The settings as they are used. */
@RunWith(AndroidJUnit4::class)
class SettingsAppTest {
    private val place = TestMail()
    private val app = createAndroidComposeRule<ComponentActivity>()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    private fun row(name: String) = hasText(name) and hasClickAction()

    private fun tap(name: String) {
        app.waitFor(row(name))
        app.onNode(row(name)).performScrollTo().performClick()
    }

    private fun back(to: String) {
        app.onNodeWithContentDescription("Back to $to").performClick()
    }

    private fun isTitled(title: String) = app.waitFor(hasText(title) and isHeading())

    private fun openSettings() {
        app.waitFor(hasContentDescription("Accounts"))
        app.onNodeWithContentDescription("Accounts").performClick()
        tap("Settings")
        isTitled("Settings")
    }

    /** What lies around the mail. */
    private fun frame(): Int {
        app.waitForIdle()
        return app.onRoot().captureToImage().asAndroidBitmap().run { getPixel(2, height / 2) }
    }

    private fun heightOf(name: String): Int {
        app.waitFor(hasContentDescription(name, substring = true))
        return app.onNode(hasContentDescription(name, substring = true)).fetchSemanticsNode().size.height
    }

    /** The list below and an opened email follow a choice at once. */
    @Test
    fun aLookIsChosenForEveryScreenAndKept() {
        val mail = place.open(samples = 50u)
        app.setContent { MerleApp(mail) }
        val comfortable = heightOf("Inès")
        openSettings()
        tap("Appearance")
        isTitled("Appearance")
        app.onNode(row("System")).assertIsSelected()
        tap("Dusk")
        val dusk = colorsOf(Appearance.DUSK, Accent.BLUE).surfaceContainer.toArgb()
        app.waitUntil(SLOW) { frame() == dusk }
        app.onNode(row("Dusk")).assertIsSelected()
        app.onNode(row("System")).assertIsNotSelected()
        tap("Orange")
        tap("Compact")
        back("Settings")
        isTitled("Settings")
        app.onNode(row("Appearance")).assert(hasText("Dusk"))
        back("Inbox")
        assertTrue("$comfortable", heightOf("Inès") < comfortable)
        assertEquals(dusk, frame())
        app.onNode(hasContentDescription("Inès", substring = true)).performClick()
        app.waitFor(hasContentDescription("Reply"))
        assertEquals(dusk, frame())
        val looks = Looks(Appearance.DUSK, Accent.ORANGE, Density.COMPACT)
        app.waitUntil(SLOW) { runBlocking { mail.read(MailStore::looks) } == looks }
        assertEquals(looks, place.open().looks.value)
    }

    @Test
    fun swipesUndoTimeAndHiddenMailAreChosenAndKept() {
        val mail = place.open(samples = 20u)
        app.setContent { MerleApp(mail) }
        openSettings()
        app.onNode(row("Undo send")).performScrollTo().assert(hasText("10 s"))
        tap("Undo send")
        tap("25 s")
        app.waitFor(row("Undo send") and hasText("25 s"))
        app.onNode(row("Hide mail in the app switcher") and isToggleable()).performScrollTo().assertIsOff().performClick()
        app.waitUntil(SLOW) { mail.hidesMail.value }
        app.onNode(row("Hide mail in the app switcher")).assertIsOn()
        tap("Inbox")
        isTitled("Inbox")
        app.onNode(row("Swipe left")).assert(hasText("Archive"))
        tap("Swipe left")
        tap("Snooze")
        app.waitFor(row("Swipe left") and hasText("Snooze"))
        tap("Inbox tabs")
        isTitled("Inbox tabs")

        val again = place.open()
        assertTrue(again.hidesMail.value)
        assertEquals(25u, runBlocking { again.read(MailStore::undoSeconds) })
        assertEquals(Swipes(trailing = RowAction.SNOOZE), runBlocking { again.swipes() })
    }

    @Test
    fun anAccountIsRenamedAndRemoved() {
        val mail = place.open(samples = 20u)
        app.setContent { MerleApp(mail) }
        openSettings()
        app.onNode(hasText("bea@example.org") and hasClickAction()).performClick()
        app.waitFor(hasSetTextAction())
        app.onNode(hasSetTextAction()).performTextReplacement("Beatrice")
        isTitled("Beatrice")
        tap("Test the connection")
        app.waitFor(hasText("Enter the app password."))
        tap("Servers and password")
        isTitled("Servers and password")
        tap("Save")
        app.waitFor(hasText("Enter the app password."))
        back("Beatrice")
        isTitled("Beatrice")
        back("Settings")
        tap("Beatrice")
        tap("Remove account…")
        app.waitFor(hasText("Remove “Beatrice”?"))
        app.onNodeWithText("Its mail is deleted from this phone and its password from Android's keystore. The mail on the server stays.").assertExists()
        app.onNodeWithText("Cancel").performClick()
        app.waitForIdle()
        assertEquals(1, runBlocking { mail.read { it.accounts() } }.size)
        tap("Remove account…")
        app.onNodeWithText("Remove account").performClick()
        app.waitFor(hasText("Get started"))
        assertEquals(0, runBlocking { mail.read { it.accounts() } }.size)
    }

    private val settings = NoticeSettings(true, NotifyShows.SENDER_AND_SUBJECT, listOf(AccountNotices(1u, "bea@example.org", NotifyMail.ALL)), true, 1_320u, 420u, false)

    @Test
    fun aRefusalLeadsToTheSystemsSettings() {
        var state by mutableStateOf(NotificationsUiState(settings.copy(on = false)))
        val asked = mutableListOf<NotificationsAction>()
        app.setContent { MerleTheme { NotificationsContent(state) { asked += it } } }
        val switch = app.onNode(row("New mail") and isToggleable())
        switch.assertIsOff().performClick()
        app.onNodeWithText("What it shows").assertDoesNotExist()
        state = state.copy(wasRefused = true)
        switch.assertIsOff()
        app.onNodeWithText("This phone doesn't let Merle show notifications. Allow them in Settings, then turn them on here.").assertExists()
        app.onNodeWithText("Open system settings").performClick()
        assertEquals(listOf(NotificationsAction.Turn(true), NotificationsAction.OpenSystemSettings), asked)
    }

    @Test
    fun thePreviewSaysWhatANotificationWould() {
        var state by mutableStateOf(NotificationsUiState(settings, isAllowed = true))
        app.setContent {
            MerleTheme {
                NotificationsContent(state) { action ->
                    val now = state.settings!!
                    state = state.copy(settings = when (action) {
                        is NotificationsAction.Show -> now.copy(shows = action.shows)
                        is NotificationsAction.SetQuietHours -> now.copy(quietHours = action.on)
                        is NotificationsAction.TellOf -> now.copy(accounts = now.accounts.map { it.copy(mail = action.mail) })
                        else -> now
                    })
                }
            }
        }
        app.onNodeWithContentDescription("A notification says: Marek Dvořák, Minutes from Thursday").assertExists()
        tap("Sender only")
        app.onNodeWithContentDescription("A notification says: Marek Dvořák").assertExists()
        tap("Only that mail came")
        app.onNodeWithContentDescription("A notification says: New mail").assertExists()
        tap("bea@example.org")
        tap("Primary only")
        app.waitFor(row("bea@example.org") and hasText("Primary only"))
        app.onNode(row("From")).performScrollTo().performClick()
        app.waitFor(isDialog())
        app.onNodeWithText("Cancel").performClick()
        app.waitForIdle()
        app.onNode(isToggleable() and hasText("Mail keeps arriving", substring = true)).performScrollTo().performClick()
        app.onNode(row("From")).assertDoesNotExist()
    }

    @Test
    fun aboutNamesTheVersionAndTheLicences() {
        app.setContent { MerleApp(place.open(samples = 5u)) }
        openSettings()
        tap("About")
        app.waitFor(hasText("Open code. Sealed letters."))
        app.onNodeWithText("Version").performScrollTo()
        app.onNode(hasText("Version") and hasText(version())).assertExists()
        tap("Copy details for a report")
        app.waitFor(row("Copy details for a report") and hasText("Copied"))
        app.runOnIdle {
            val copied = app.activity.run { getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager }.primaryClip!!.getItemAt(0).text.toString()
            assertTrue(copied, version() in copied && Build.MODEL in copied)
        }
        tap("Licences")
        isTitled("Licences")
        app.waitFor(hasText("AndroidX", substring = true) and hasText("Apache-2.0"))
        app.waitUntil(SLOW) { app.onAllNodes(hasText("AGPL-3.0-or-later", substring = true) or hasText("MIT", substring = true)).fetchSemanticsNodes().isNotEmpty() }
    }

    private fun largest(content: @Composable () -> Unit) = app.setContent { LargestText(content) }

    private fun assertWhole(vararg texts: String) {
        for (text in texts) {
            app.onNodeWithText(text, useUnmergedTree = true).performScrollTo()
            app.assertIsNotCutOff(text)
        }
    }

    @Test
    fun theLargestTextIsNotCutOff() {
        val accounts = runBlocking { place.open(samples = 5u).read { it.accounts() } }
        var page by mutableStateOf(0)
        val name = TextFieldState("Beatrice Mora")
        largest {
            when (page) {
                0 -> SettingsContent(SettingsUiState(undoSeconds = 10u), accounts, emptyMap()) {}
                1 -> AccountContent(AccountUiState(connection = Connection.Failed(Words.Said("No answer from 127.0.0.1."))), accounts.single(), null, null, name) {}
                2 -> ServersContent(ServersUiState(), SignInFields(""), "Bea", {}) {}
                3 -> AppearanceContent(usualLooks, {}) {}
                4 -> NotificationsContent(NotificationsUiState(settings, isAllowed = true)) {}
                5 -> AboutScreen({}) {}
                6 -> InboxSettingsContent(Swipes(), {}, {}) {}
            }
        }
        assertWhole("Settings", "bea@example.org", "Appearance", "Notifications", "How long Merle waits before a message leaves.", "Hide mail in the app switcher", "10 s")
        page = 1
        assertWhole("Name others see", "Servers and password", "Test the connection", "No answer from 127.0.0.1.", "Remove account…")
        page = 2
        assertWhole("Servers and password", "Save")
        page = 3
        assertWhole("System", "Dusk", "Orange", "Comfortable", "Two lines and a photo", "Merle follows this phone's text size.", "Open system settings")
        page = 4
        assertWhole("New mail", "Minutes from Thursday", "Sender and subject", "bea@example.org", "All new mail", "All day on Saturday and Sunday")
        page = 5
        assertWhole("Open code. Sealed letters.", "Source code", "Licences", "Never an address, a server or a path.")
        page = 6
        assertWhole("Swipe right", "Swipe left", "Inbox tabs")
    }
}
