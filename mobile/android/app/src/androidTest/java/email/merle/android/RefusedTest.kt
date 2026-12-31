package email.merle.android

import android.text.format.DateUtils
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.data.MailRepository
import email.merle.android.design.dayInSentence
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionViewModel
import email.merle.android.session.keepRefusals
import email.merle.android.session.refusal
import email.merle.android.session.refusals
import email.merle.core.SyncNews
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.TextStyle
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** A password the server no longer takes. */
@RunWith(AndroidJUnit4::class)
class RefusedTest {
    @get:Rule val place = TestMail()
    private val context = InstrumentationRegistry.getInstrumentation().targetContext

    private suspend fun opened(mail: MailRepository) = SessionViewModel(mail).also { session -> session.uiState.until { it.phase != Phase.Opening } }

    private fun CoroutineScope.listen(session: SessionViewModel, said: MutableList<ULong>): Job = launch { session.refused.collect(said::add) }

    @Test
    fun theDayOfTheFirstRefusalStaysUntilAPasswordWorks() = onMain {
        val mail = place.open(samples = 20u)
        val session = opened(mail)
        val account = session.uiState.value.accounts.single().id
        val said = mutableListOf<ULong>()
        val listening = listen(session, said)
        assertNull(session.uiState.value.refusal(account, context))
        session.hear(SyncNews.Refused("no"))
        assertEquals("The server refused the password today. Nothing new comes in until it's updated.", session.uiState.value.refusal(account, context))
        eventually { said == listOf(account) }
        val first = session.uiState.value.refusals.getValue(account)
        eventually { Instant.now().toEpochMilli() > first.toEpochMilli() }
        session.hear(SyncNews.Refused("no"))
        assertEquals(first, session.uiState.value.refusals[account])
        eventually { mail.refusals().isNotEmpty() }
        listening.cancel()

        val kept = mapOf(account to Instant.ofEpochMilli(first.toEpochMilli()))
        val again = opened(mail)
        val listeningAgain = listen(again, said)
        assertEquals("it is kept when the app starts again", kept, again.uiState.value.refusals)
        again.hear(SyncNews.Refused("no"))
        again.hear(SyncNews.Waiting("no network"))
        assertEquals(kept, again.uiState.value.refusals)
        again.hear(SyncNews.InStep)
        assertNull(again.uiState.value.refusal(account, context))
        eventually { mail.refusals().isEmpty() }
        again.hear(SyncNews.Refused("no"))
        eventually { said.size > 1 }
        assertEquals("it is said once, and another time is news again", listOf(account, account), said)
        listeningAgain.cancel()
    }

    /** Its account is gone, and the next one can get its number. */
    @Test
    fun aRefusalGoesWithTheLastAccount() = onMain {
        val mail = place.open()
        mail.keepRefusals(mapOf(1uL to Instant.now()))
        assertTrue(opened(mail).uiState.value.refusals.isEmpty())
        eventually { mail.refusals().isEmpty() }
    }

    @Test
    fun withSeveralAccountsItNamesTheOne() = onMain {
        FakeMailServer("secret").use { server ->
            val session = opened(place.twoAccounts(server))
            val (bea, ada) = session.uiState.value.accounts.map { it.id }
            session.hear(SyncNews.Refused("no"), bea)
            assertEquals("The server refused the password of bea@example.org today. Nothing new comes in until it's updated.", session.uiState.value.refusal(bea, context))
            assertNull(session.uiState.value.refusal(ada, context))
            assertEquals(Link.Connecting, session.uiState.value.link(ada))
        }
    }

    @Test
    fun aDayGoneIsCalledByItsName() {
        val zone = ZoneId.systemDefault()
        // Its last minute, less than whole days ago.
        fun late(ago: Long) = LocalDate.now().minusDays(ago).atTime(23, 59).atZone(zone).toInstant()
        assertEquals("today", dayInSentence(context, LocalDate.now().atStartOfDay(zone).toInstant()))
        assertEquals("yesterday", dayInSentence(context, late(1)))
        for (ago in 2L..6L) assertEquals("on ${LocalDate.now().minusDays(ago).dayOfWeek.getDisplayName(TextStyle.FULL, Locale.getDefault())}", dayInSentence(context, late(ago)))
        assertEquals("its name is today's", "on ${DateUtils.formatDateTime(context, late(7).toEpochMilli(), DateUtils.FORMAT_SHOW_DATE)}", dayInSentence(context, late(7)))
    }

    @Test
    fun aNewPasswordIsTriedAndBringsTheMailBack() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            val account = mail.signedIn(server)
            server.password = "changed"
            val session = opened(mail)
            session.isOnScreen(true)
            session.uiState.until { account in it.refusals }
            session.askToSignInAgain(account)
            session.newPassword.setTextAndPlaceCursorAtEnd("wrong")
            session.signInAgain()
            assertNotNull(session.uiState.until { it.signInAgain?.isBusy == false }.signInAgain?.failure)
            assertTrue("it is still refused", account in session.uiState.value.refusals)
            session.newPassword.setTextAndPlaceCursorAtEnd("changed")
            session.signInAgain()
            session.uiState.until { it.signInAgain == null && it.refusals.isEmpty() && it.link(account) == Link.InStep }
            assertEquals("changed", place.passwords.load(account))
            assertEquals("", session.newPassword.text.toString())
            session.isOnScreen(false)
        }
    }
}
