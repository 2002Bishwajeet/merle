package email.merle.android

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.lifecycle.SavedStateHandle
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.signin.SignInUiState.Field
import email.merle.android.signin.SignInUiState.Step
import email.merle.android.signin.SignInViewModel
import email.merle.android.signin.typed
import email.merle.core.BrowserSignIn
import email.merle.core.FoundServers
import email.merle.core.MailException
import email.merle.core.Servers
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

private const val BEA = "bea@example.org"

@RunWith(AndroidJUnit4::class)
class SignInTest {
    @get:Rule val place = TestMail()
    private val unreachable = servers(1, 1)

    private fun servers(imapPort: Int, smtpPort: Int) =
        Servers("127.0.0.1", imapPort.toUShort(), BEA, "127.0.0.1", smtpPort.toUShort(), false, BEA)

    private fun signIn(
        mail: MailRepository = place.open(),
        signedIn: suspend () -> Unit = { fail("signed in") },
        saved: SavedStateHandle = SavedStateHandle(),
        find: suspend (String) -> FoundServers?,
    ) = SignInViewModel(mail, saved, find, signedIn).apply {
        start()
        fields.address.setTextAndPlaceCursorAtEnd(" $BEA ")
    }

    private suspend fun SignInViewModel.after(work: SignInViewModel.() -> Unit) = run {
        work()
        uiState.until { !it.isBusy }
    }

    @Test
    fun anAddressWithoutADomainIsCorrectedWhereItIsTyped() = onMain {
        val signIn = signIn { error("looked up") }
        signIn.fields.address.setTextAndPlaceCursorAtEnd("bea")
        val state = signIn.after { lookUp() }
        assertEquals(listOf(Step.ADDRESS), state.path)
        assertEquals(Words.Said("Enter your email address, like ada@example.org."), state.words(Field.EMAIL))
    }

    @Test
    fun foundServersLeadToThePassword() = onMain {
        val signIn = signIn { email ->
            assertEquals(BEA, email)
            FoundServers(unreachable, null, null)
        }
        val state = signIn.after { lookUp() }
        assertEquals(listOf(Step.ADDRESS, Step.PASSWORD), state.path)
        assertEquals("example.org", state.domain)
        assertEquals("127.0.0.1", signIn.fields.imapHost.typed)
    }

    @Test
    fun serversTheNetworkCouldHaveForgedAreShownFirst() = onMain {
        val state = signIn { FoundServers(unreachable, "unencrypted", null) }.after { lookUp() }
        assertEquals(listOf(Step.ADDRESS, Step.SERVERS), state.path)
        assertEquals("unencrypted", state.found?.warning)
    }

    @Test
    fun serversNobodyKnowsAreTyped() = onMain {
        val signIn = signIn { null }
        assertEquals(listOf(Step.ADDRESS, Step.SERVERS), signIn.after { lookUp() }.path)
        assertEquals("993" to "465", signIn.fields.imapPort.typed to signIn.fields.smtpPort.typed)
        assertNotNull(signIn.after { signIn() }.words(Field.PASSWORD))
        signIn.fields.password.setTextAndPlaceCursorAtEnd("secret")
        val state = signIn.after { signIn() }
        assertNotNull(state.words(Field.IMAP_HOST))
        assertNull(state.words(Field.PASSWORD))
    }

    @Test
    fun microsoftIsSaidToComeLater() = onMain {
        val state = signIn { FoundServers(unreachable, null, BrowserSignIn.MICROSOFT) }.after { lookUp() }
        assertEquals(listOf(Step.ADDRESS), state.path)
        assertEquals(Words.Own(R.string.microsoft_later), state.words(Field.EMAIL))
    }

    @Test
    fun goingBackDuringALookUpStaysBack() = onMain {
        val answer = CompletableDeferred<FoundServers>()
        val signIn = signIn { answer.await() }
        signIn.lookUp()
        signIn.back()
        answer.complete(FoundServers(unreachable, null, null))
        assertEquals(emptyList<Step>(), signIn.uiState.until { !it.isBusy }.path)
    }

    @Test
    fun aServerThatCannotBeReachedKeepsWhatWasTypedAndNoAccount() = onMain {
        val mail = place.open()
        val signIn = signIn(mail) { FoundServers(unreachable, null, null) }
        signIn.after { lookUp() }
        signIn.fields.password.setTextAndPlaceCursorAtEnd("secret")
        val state = signIn.after { signIn() }
        assertEquals(listOf(Step.ADDRESS, Step.PASSWORD, Step.SERVERS), state.path)
        assertTrue((state.words(null) as Words.Said).text.contains("127.0.0.1"))
        assertEquals("secret", signIn.fields.password.typed)
        assertEquals(0, mail.read { it.accounts() }.size)
    }

    @Test
    fun withoutAConnectionThePasswordPageStaysAndSaysSo() = onMain {
        val offline = object : MailRepository(place.directory, place.passwords, { KEY }) {
            override suspend fun signIn(email: String, password: String, servers: Servers): ULong = throw MailException.Offline("offline")
        }
        val signIn = signIn(offline) { FoundServers(unreachable, null, null) }
        signIn.after { lookUp() }
        signIn.fields.password.setTextAndPlaceCursorAtEnd("secret")
        val state = signIn.after { signIn() }
        assertEquals(Step.PASSWORD, state.step)
        assertEquals(Words.Said("offline"), state.words(null))
    }

    @Test
    fun theAddressIsStillThereAfterAndroidEndedTheApp() = onMain {
        val saved = SavedStateHandle()
        signIn(saved = saved) { FoundServers(unreachable, null, null) }.after { lookUp() }
        val again = SignInViewModel(place.open(), saved) { fail("signed in") }
        assertEquals(listOf(Step.ADDRESS), again.uiState.value.path)
        assertEquals(BEA, again.fields.address.typed)
    }

    @Test
    fun aPasswordIsNotKeptForAnotherAddress() = onMain {
        val signIn = signIn { FoundServers(unreachable, null, null) }
        signIn.after { lookUp() }
        signIn.fields.password.setTextAndPlaceCursorAtEnd("secret")
        signIn.back()
        signIn.fields.address.setTextAndPlaceCursorAtEnd("bea@example.com")
        signIn.after { lookUp() }
        assertEquals("", signIn.fields.password.typed)
    }

    @Test
    fun aServerThatTakesThePasswordLeavesAnAccountAndItsPassword() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            var signedIn = 0
            val signIn = signIn(mail, { signedIn++ }) { FoundServers(servers(server.imapPort, server.smtpPort), null, null) }
            signIn.after { lookUp() }
            signIn.fields.password.setTextAndPlaceCursorAtEnd("wrong")
            val refused = signIn.after { signIn() }
            assertNotNull(refused.toString(), refused.words(Field.PASSWORD))
            assertEquals(Step.SERVERS, refused.step)
            assertEquals(0, mail.read { it.accounts() }.size)

            signIn.fields.password.setTextAndPlaceCursorAtEnd("secret")
            assertEquals(listOf(Step.GETTING), signIn.after { signIn() }.path)
            assertEquals(1, signedIn)
            assertEquals("", signIn.fields.password.typed)
            val account = mail.read { it.accounts().single() }
            assertEquals(BEA, account.person.email)
            assertEquals("secret", place.passwords.load(account.id))

            place.passwords.removeAll()
            mail.signInAgain(account, "secret")
            assertEquals(listOf(account), mail.read { it.accounts() })
            assertEquals("secret", place.passwords.load(account.id))
        }
    }

    @Test
    fun anAccountWhosePasswordCannotBeKeptIsNotKeptEither() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            // In the way of the password, whichever id the account gets. Opening an empty store clears such files.
            mail.read { it.accounts() }
            repeat(10) { File(place.directory, "password-$it.new").mkdirs() }
            val refused = runCatching { mail.signIn(BEA, "secret", servers(server.imapPort, server.smtpPort)) }
            assertTrue(refused.exceptionOrNull().toString(), refused.exceptionOrNull() is java.io.IOException)
            assertEquals(0, mail.read { it.accounts() }.size)
        }
    }
}
