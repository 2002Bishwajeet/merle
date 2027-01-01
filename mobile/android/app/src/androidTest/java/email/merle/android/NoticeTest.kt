package email.merle.android

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import android.content.Intent
import android.os.Build
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isHeading
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.WorkInfo
import androidx.work.WorkManager
import email.merle.android.data.CheckPlan
import email.merle.android.data.CheckWorker
import email.merle.android.data.MailRepository
import email.merle.android.data.NoticeTarget
import email.merle.android.data.Notifications
import email.merle.android.data.plan
import email.merle.android.notifications.NotificationsViewModel
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionViewModel
import email.merle.core.ListAction
import email.merle.core.MailException
import email.merle.core.MailNotice
import email.merle.core.NoticeEmail
import email.merle.core.NotifyMail
import email.merle.core.NotifyShows
import java.time.Duration
import java.time.Instant
import java.time.LocalTime
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith

/** The mail that is looked for while the app is closed, and what the system then shows of it. */
@RunWith(AndroidJUnit4::class)
class NoticeTest {
    private val phone = InstrumentationRegistry.getInstrumentation()
    private val context = phone.targetContext
    private val manager = context.getSystemService(NotificationManager::class.java)
    private val place = TestMail()
    private val app = createEmptyComposeRule()
    private val plans = CopyOnWriteArrayList<CheckPlan>()

    @get:Rule val rules: RuleChain = RuleChain.outerRule(place).around(app)

    @Before
    fun allow() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) phone.uiAutomation.grantRuntimePermission(context.packageName, Manifest.permission.POST_NOTIFICATIONS)
        manager.cancelAll()
    }

    @After
    fun clear() {
        manager.cancelAll()
        plan(CheckPlan(), context)
        (context.applicationContext as MerleApplication).mail = null
    }

    private class Switch(var isOn: Boolean)

    private fun open(samples: UInt = 0u, allowed: Switch = Switch(true)) = place.open(samples, notifications = object : Notifications(context) {
        override val isAllowed get() = allowed.isOn && super.isAllowed
    }) { plans += it }

    /** What is shown, without the notices that only hold those of an account together. */
    private val shown get() = manager.activeNotifications.filter { it.notification.flags and Notification.FLAG_GROUP_SUMMARY == 0 }
    private fun Notification.says(name: String) = extras.getCharSequence(name)?.toString().orEmpty()
    private val said get() = shown.map { it.notification.says(Notification.EXTRA_TITLE) to it.notification.says(Notification.EXTRA_TEXT) }

    /** The system takes a moment to show them. */
    private suspend fun showsThursday() {
        eventually { said.isNotEmpty() }
        assertEquals(listOf("Ada Lovelace" to "Thursday"), said)
    }

    private suspend fun MailRepository.isOpen() = SessionViewModel(this).also { session -> session.uiState.until { it.phase != Phase.Opening } }

    /** Signed in, told of new mail, and left. */
    private suspend fun MailRepository.left(server: FakeMailServer): ULong {
        server.inbox += "Monday"
        return signedIn(server).also {
            read { it.setNoticesOn(true) }
            isInFront(false)
        }
    }

    @Test
    fun notificationsAreOffUntilTheyAreTurnedOnAndTheSystemAllowsThem() = onMain {
        val allowed = Switch(false)
        val mail = open(samples = 5u, allowed)
        val page = NotificationsViewModel(mail).apply { load() }
        page.uiState.until { it.settings != null }.run { assertFalse(isOn || isRefused || settings!!.on) }

        page.asking()
        assertTrue(page.uiState.value.isOn)
        page.turnOn()
        page.uiState.value.run { assertTrue(!isOn && isRefused) }
        assertFalse(mail.read { it.noticeSettings() }.on)

        // Allowed in the system's settings meanwhile.
        allowed.isOn = true
        page.load()
        page.uiState.until { it.isAllowed }.run { assertFalse(isOn || isRefused) }
        page.turnOn()
        assertTrue(page.uiState.value.isOn)
        eventually { mail.read { it.noticeSettings() }.on }

        // And taken back there.
        allowed.isOn = false
        page.load()
        page.uiState.until { !it.isAllowed }.run { assertTrue(!isOn && isRefused) }
    }

    @Test
    fun whatIsToldOfAndWhenIsKept() = onMain {
        val mail = open(samples = 5u)
        val account = mail.read { it.accounts() }.single().id
        val page = NotificationsViewModel(mail).apply { load() }
        page.uiState.until { it.settings != null }.settings!!.run { assertEquals(listOf(1_320, 480), listOf(quietFrom, quietTo).map { it.toInt() }) }
        page.turnOn()
        page.show(NotifyShows.SENDER_ONLY)
        page.tellOf(NotifyMail.PRIMARY, account)
        page.setQuietHours(true)
        page.setQuietTimes(1_410u, 390u)
        page.setQuietWeekends(true)
        eventually { mail.read { it.noticeSettings() }.quietWeekends }
        val again = NotificationsViewModel(open()).apply { load() }.uiState.until { it.settings != null }.settings!!
        assertEquals(page.uiState.value.settings, again)
        again.run {
            assertTrue(on && quietHours && quietWeekends)
            assertEquals(NotifyShows.SENDER_ONLY, shows)
            assertEquals(listOf(NotifyMail.PRIMARY), accounts.map { it.mail })
            assertEquals(listOf(1_410, 390), listOf(quietFrom, quietTo).map { it.toInt() })
        }
        // What can't be kept doesn't stay on the screen.
        page.setQuietTimes(1_440u, 0u)
        assertEquals("Pick a time of day.", page.uiState.until { it.failure != null }.failure!!.text(context))
        assertEquals(again, page.uiState.value.settings)
    }

    @Test
    fun aCheckTellsOfNewMailOnce() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = open()
            mail.left(server)
            server.inbox += "Thursday"
            mail.check()
            showsThursday()
            shown.single().notification.run {
                assertEquals(Notification.VISIBILITY_PRIVATE, visibility)
                assertEquals("New mail", publicVersion.says(Notification.EXTRA_TITLE))
                assertEquals("", publicVersion.says(Notification.EXTRA_TEXT))
            }
            assertFalse(manager.getNotificationChannel("mail").canShowBadge())
            assertTrue(plans.last().isRegular)

            manager.cancelAll()
            eventually { shown.isEmpty() }
            mail.check()
            assertEquals(emptyList<Any>(), said)
        }
    }

    @Test
    fun aNoticeGoesOnceItsEmailWasRead() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = open()
            mail.left(server)
            server.inbox += "Thursday"
            mail.check()
            showsThursday()
            val target = shown.single()
            val inbox = mail.inbox()
            val thread = mail.read { store -> store.threads(inbox, store.conversations(inbox, null).map { it.id }).first { it.subject == "Thursday" }.id }
            mail.list().act(ListAction.Read(true), inbox, thread)
            eventually { !mail.read { store -> store.threads(inbox, listOf(thread)).single().unread } }
            mail.isInFront(true)
            eventually { manager.activeNotifications.none { it.id == target.id } }
        }
    }

    /** Leaving the app plans the checks, and ends the sync that would find the mail before them. */
    @Test
    fun mailThatComesAfterTheAppWasLeftIsToldOf() = onMain {
        FakeMailServer("secret").use { server ->
            server.inbox += "Monday"
            val mail = open()
            val account = mail.signedIn(server)
            mail.read { it.setNoticesOn(true) }
            val session = mail.isOpen()
            session.isOnScreen(true)
            session.uiState.until { it.link(account) == Link.InStep }
            server.inbox += "Tuesday"
            session.checkNow()
            eventually { mail.read { store -> store.conversations(store.folders().first { it.account == account }.id, null).size } == 2 }
            mail.check()
            assertEquals("in front nothing is told of", emptyList<Any>(), said)

            session.isOnScreen(false)
            eventually { plans.lastOrNull()?.isRegular == true && server.imapClients == 0 }
            server.inbox += "Thursday"
            mail.check()
            showsThursday()
        }
    }

    @Test
    fun withoutNotificationsNothingIsPlannedOrTold() = onMain {
        FakeMailServer("secret").use { server ->
            server.inbox += "Monday"
            val allowed = Switch(true)
            val mail = open(allowed = allowed)
            mail.planChecks()
            assertEquals("without an account", CheckPlan(), plans.last())
            mail.signedIn(server)
            mail.isInFront(false)
            server.inbox += "Thursday"
            mail.check()
            assertEquals("not turned on", CheckPlan(), plans.last())
            assertEquals(emptyList<Any>(), said)
            mail.read { it.setNoticesOn(true) }
            mail.planChecks()
            assertEquals(CheckPlan(isRegular = true), plans.last())
            allowed.isOn = false
            server.inbox += "Friday"
            mail.check()
            assertEquals("not allowed", CheckPlan(), plans.last())
            assertEquals(emptyList<Any>(), said)
        }
    }

    @Test
    fun noticesOfAnAccountGoWithIt() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = open(samples = 5u)
            val bea = mail.read { it.accounts() }.single().id
            server.inbox += "Monday"
            val ada = mail.signedIn(server, "ada@example.net")
            mail.read { it.setNoticesOn(true) }
            mail.isInFront(false)
            server.inbox += "Thursday"
            mail.check()
            mail.notifications!!.show(MailNotice(77u, bea, null, "Bea's", "Paris", false))
            eventually { shown.size == 2 }
            assertEquals("one group for each account", 2, shown.map { it.notification.group }.toSet().size)
            mail.removeAccount(ada)
            eventually { said == listOf("Bea's" to "Paris") }
            eventually { manager.activeNotifications.size == 2 }
            mail.notifications.takeAway(listOf(77u))
            eventually { manager.activeNotifications.isEmpty() }
        }
    }

    /** What waited for its time goes out with a check, with notifications off as well. */
    @Test
    fun aMessageThatIsDueIsSentWhileTheAppIsClosed() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = open()
            val account = mail.left(server)
            mail.read { it.setNoticesOn(false) }
            val due = Instant.now().plusSeconds(3)
            mail.sendFrom(account, at = due)
            mail.planChecks()
            plans.last().run {
                assertFalse(isRegular)
                assertTrue("$at", Duration.between(due, at!!).abs() <= Duration.ofSeconds(1))
            }
            eventually { Instant.now() > due.plusSeconds(1) }
            mail.check()
            assertEquals(1, server.sent.size)
            assertEquals(emptyList<Any>(), said)
            assertEquals(CheckPlan(), plans.last())
        }
    }

    @Test
    fun whatBecameOfADueMessageIsToldWithoutItsWords() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = open()
            val account = mail.left(server)
            val due = Instant.now().plusSeconds(3)
            mail.sendFrom(account, at = due)
            val refused = mail.sendFrom(account, "refused@example.org", due)
            eventually { Instant.now() > due.plusSeconds(1) }
            mail.check()
            eventually { said.toSet() == setOf("Message sent" to "", "Message not sent" to "It's back in Drafts.") }
            // Opened, there is nothing left to tell.
            mail.openDraft(refused)
            mail.forget(refused)
            eventually { said == listOf("Message sent" to "") }
        }
    }

    @Test
    fun theEndOfTheQuietHoursIsPlanned() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = open()
            mail.left(server)
            val now = LocalTime.now().toSecondOfDay() / 60
            val minute = { it: Int -> Math.floorMod(it, 24 * 60).toUShort() }
            mail.read {
                it.setQuietTimes(minute(now - 60), minute(now + 60))
                it.setQuietHours(true)
            }
            server.inbox += "Thursday"
            mail.check()
            assertEquals(emptyList<Any>(), said)
            val ends = plans.last().at!!
            assertTrue("$ends", Duration.between(Instant.now(), ends) in Duration.ofMinutes(57)..Duration.ofMinutes(61))
        }
    }

    @Test
    fun theSystemRunsTheChecksAsPlanned() = runBlocking {
        val work = WorkManager.getInstance(context)
        fun planned(name: String) = work.getWorkInfosForUniqueWork(name).get().filter { !it.state.isFinished }
        val at = Instant.now().plusSeconds(3_600)
        plan(CheckPlan(isRegular = true, at = at), context)
        val (regular, once) = listOf("check", "check-at").map { planned(it).single() }
        assertEquals(TimeUnit.MINUTES.toMillis(15), regular.periodicityInfo!!.repeatIntervalMillis)
        assertEquals(TimeUnit.MINUTES.toMillis(15), regular.initialDelayMillis)
        assertNull(once.periodicityInfo)
        assertTrue(once.initialDelayMillis in 3_500_000..3_600_000)
        assertTrue(listOf(regular, once).all { it.constraints.requiredNetworkType == NetworkType.CONNECTED })
        // The regular one keeps its turn.
        plan(CheckPlan(isRegular = true), context)
        assertEquals(regular.id, planned("check").single().id)
        assertEquals(emptyList<WorkInfo>(), planned("check-at"))
        plan(CheckPlan(), context)
        assertEquals(emptyList<WorkInfo>(), planned("check"))
    }

    @Test
    fun aCheckOfTheSystemLooksAfterTheMail() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = open()
            mail.left(server)
            (context.applicationContext as MerleApplication).mail = mail
            server.inbox += "Thursday"
            val work = WorkManager.getInstance(context)
            val request = OneTimeWorkRequestBuilder<CheckWorker>().build()
            work.enqueue(request)
            eventually { work.getWorkInfoById(request.id).get()?.state == WorkInfo.State.SUCCEEDED }
            showsThursday()
        }
    }

    @Test
    fun whatANoticeOpensIsReadBack() {
        for (target in listOf(NoticeTarget(3u), NoticeTarget(ULong.MAX_VALUE, NoticeEmail(1u, 2u, 3u)))) {
            assertEquals(target, NoticeTarget.from(Intent().also(target::putInto)))
        }
        assertNull(NoticeTarget.from(Intent()))
        assertThrows(MailException::class.java) { runBlocking { open(samples = 1u).read { it.setQuietTimes(1_440u, 0u) } } }
    }

    /** An email of the inbox, by its subject. */
    private fun MailRepository.anEmail(): Pair<String, NoticeTarget> = runBlocking {
        read { store ->
            val inbox = store.folders().first()
            val thread = store.threads(inbox.id, store.conversations(inbox.id, null).map { it.id }).first { store.conversation(inbox.id, it.id).messages.size == 1 }
            thread.subject!! to NoticeTarget(inbox.account, NoticeEmail(inbox.id, thread.id, store.conversation(inbox.id, thread.id).messages.single().id))
        }
    }

    /** Runs the app itself on [mail], started as [target] says. */
    private fun running(mail: MailRepository, target: NoticeTarget?, use: (ActivityScenario<MainActivity>) -> Unit) {
        (context.applicationContext as MerleApplication).mail = mail
        val intent = Intent(context, MainActivity::class.java)
        target?.putInto(intent)
        ActivityScenario.launch<MainActivity>(intent).use(use)
    }

    @Test
    fun aNoticeOpensItsEmailWhenTheAppWasClosed() {
        val mail = open(samples = 20u)
        val (subject, target) = mail.anEmail()
        running(mail, target) {
            app.waitFor(hasText(subject) and isHeading())
            app.waitUntil(SLOW) { mail.tapped.value == null }
        }
    }

    @Test
    fun aNoticeOpensItsEmailOverWhateverIsOpen() {
        val mail = open(samples = 20u)
        val (subject, target) = mail.anEmail()
        running(mail, null) {
            app.waitFor(hasContentDescription(subject, substring = true))
            mail.notifications!!.show(MailNotice(5u, target.account, target.email, "Ada", subject, false))
            app.waitUntil(SLOW) { shown.isNotEmpty() }
            shown.single().notification.contentIntent.send()
            app.waitFor(hasText(subject) and isHeading())
        }
    }

    @Test
    fun aNoticeWhoseEmailIsGoneOpensTheInbox() {
        val mail = open(samples = 20u)
        val target = runBlocking { mail.read { NoticeTarget(it.accounts().single().id, NoticeEmail(it.folders().first().id, 9_999u, 9_999u)) } }
        running(mail, target) {
            app.waitUntil(SLOW) { mail.tapped.value == null }
            app.onNodeWithText("Inbox").assertExists()
        }
    }
}
