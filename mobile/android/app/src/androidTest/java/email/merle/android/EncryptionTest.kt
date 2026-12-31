package email.merle.android

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.compose.ComposeAction
import email.merle.android.compose.ComposeUiState
import email.merle.android.compose.ComposeViewModel
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.core.KeyDecision
import email.merle.core.KeyState
import email.merle.core.RecipientKey
import java.time.Instant
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

private const val INES = "ines@example.org"
private const val NORA = "nora@example.org"
private const val PAOLA = "paola@example.net"

/** Who a message can be encrypted to, with the made-up keys: nothing goes over the network. */
@RunWith(AndroidJUnit4::class)
class EncryptionTest {
    @get:Rule val place = TestMail()
    private val mail by lazy { place.open(samples = 50u) }

    /** One to [people], whose keys are listed. */
    private suspend fun messageTo(people: String) = mail.writing().apply {
        type(people)
        subject.setTextAndPlaceCursorAtEnd("Lisbon")
        on(ComposeAction.CheckKeys)
        uiState.until { it.recipients.isNotEmpty() }
    }

    private fun ComposeUiState.keyOf(email: String) = recipients.first { it.person.email == email }.key

    /** Looks for the key of [email], to the end. */
    private suspend fun ComposeViewModel.look(email: String): ComposeUiState {
        on(ComposeAction.FindKey(uiState.value.recipients.first { it.person.email == email }.person))
        assertEquals(setOf(email), uiState.value.searched)
        return uiState.until { it.searched.isEmpty() }
    }

    @Test
    fun everyRecipientIsListedWithTheirKey() = onMain {
        val state = messageTo("$INES, $NORA").uiState.value
        assertEquals(listOf(INES, NORA), state.recipients.map { it.person.email })
        assertEquals(listOf(RecipientKey.Ready, RecipientKey.Missing("example.org")), state.recipients.map { it.key })
        assertTrue("nobody is asked unless it is tapped", state.searched.isEmpty() && state.unfound.isEmpty())
    }

    @Test
    fun aKeyFoundIsUsedOnceItIsAccepted() = onMain {
        for (decision in listOf(KeyDecision.REJECTED, KeyDecision.ACCEPTED, KeyDecision.CHECKED)) {
            val place = TestMail()
            val model = place.open(samples = 50u).writing()
            model.type(PAOLA)
            model.on(ComposeAction.CheckKeys)
            model.uiState.until { it.recipients.isNotEmpty() }
            assertEquals(RecipientKey.Missing("example.net"), model.uiState.value.keyOf(PAOLA))
            val state = model.look(PAOLA)
            assertTrue(state.unfound.isEmpty())
            val found = (state.keyOf(PAOLA) as RecipientKey.NotInUse).key
            assertEquals(PAOLA to KeyState.NOT_CHECKED, found.email to found.state)
            model.on(ComposeAction.Decide(found, decision))
            val after = model.uiState.until { it.keyOf(PAOLA) !is RecipientKey.NotInUse }
            assertEquals(decision.name, if (decision == KeyDecision.REJECTED) RecipientKey.Missing("example.net") else RecipientKey.Ready, after.keyOf(PAOLA))
            if (decision != KeyDecision.REJECTED) continue
            // Looked for again, it isn't offered again, and that is said.
            val again = model.look(PAOLA)
            assertEquals(RecipientKey.Missing("example.net"), again.keyOf(PAOLA))
            assertEquals(Words.Said("Found a key for $PAOLA (keys.openpgp.org), but kept the one you already decided on."), again.unfound[PAOLA])
        }
    }

    @Test
    fun aKeyNobodyHasAndOneThatCannotBeAskedForAreToldApart() = onMain {
        val offline = "offline@example.net"
        val model = messageTo("$NORA, $offline")
        assertEquals(Words.Said("No key found for $NORA."), model.look(NORA).unfound[NORA])
        val why = (model.look(offline).unfound[offline] as Words.Said).text
        assertTrue(why, why.startsWith("Merle couldn't look for the key of $offline."))
        assertNull("it is said in the sheet alone", withTimeoutOrNull(100) { mail.told.first() })
    }

    @Test
    fun aKeyIsLookedForOnceAtATime() = onMain {
        val goesOn = CompletableDeferred<Unit>()
        var asked = 0
        val slow = object : MailRepository(place.directory, place.passwords, { KEY }, { it.addSampleMail(50u) }) {
            override suspend fun findKey(email: String): String? {
                asked += 1
                goesOn.await()
                return super.findKey(email)
            }
        }
        val model = slow.writing()
        model.type(NORA)
        model.on(ComposeAction.CheckKeys)
        val nora = model.uiState.until { it.recipients.isNotEmpty() }.recipients.single().person
        assertEquals("nobody is asked unless it is tapped", 0, asked)
        repeat(2) { model.on(ComposeAction.FindKey(nora)) }
        assertEquals(setOf(NORA), model.uiState.value.searched)
        goesOn.complete(Unit)
        model.uiState.until { it.searched.isEmpty() }
        assertEquals(1, asked)
        assertEquals(setOf(NORA), model.uiState.value.unfound.keys)
        model.on(ComposeAction.FindKey(nora))
        model.uiState.until { it.searched.isEmpty() }
        assertEquals("tapped again, it is asked again", 2, asked)
    }

    @Test
    fun whatIsToBeEncryptedNeverGoesOutInTheClear() = onMain {
        val model = messageTo(NORA)
        model.on(ComposeAction.Encrypt(true))
        model.uiState.until { it.state?.encrypted == true }
        for (time in listOf(null, Instant.now().plusSeconds(3_600))) {
            model.on(ComposeAction.Send(time))
            val told = (mail.nextTold() as Words.Said).text
            assertTrue(told, "No key for $NORA." in told)
            assertNull(model.uiState.value.ending)
        }
        assertTrue(mail.read { it.scheduled() }.isEmpty())
    }
}
