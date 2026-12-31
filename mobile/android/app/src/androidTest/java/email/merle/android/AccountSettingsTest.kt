package email.merle.android

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ImageDecoder
import android.graphics.Paint
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.lifecycle.viewModelScope
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.account.AccountUiState.Connection
import email.merle.android.account.AccountViewModel
import email.merle.android.account.ServersViewModel
import email.merle.android.account.squarePhoto
import email.merle.android.account.words
import email.merle.android.data.MailRepository
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionViewModel
import email.merle.android.signin.SignInUiState.Field
import email.merle.android.signin.typed
import email.merle.core.AccountRemoval
import email.merle.core.MailException
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import kotlinx.coroutines.cancel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** What the settings do with an account, against a server that isn't real. */
@RunWith(AndroidJUnit4::class)
class AccountSettingsTest {
    @get:Rule val place = TestMail()

    private suspend fun MailRepository.shown() = SessionViewModel(this).also { session ->
        session.uiState.until { it.phase == Phase.SignedIn }
        session.isOnScreen(true)
    }

    private suspend fun SessionViewModel.isInStep(account: ULong) = uiState.until { it.link(account) == Link.InStep }

    private suspend fun ServersViewModel.saved() {
        save()
        uiState.until { !it.isBusy }
    }

    private suspend fun MailRepository.serversOf(account: ULong, session: SessionViewModel) =
        ServersViewModel(this, session, account).also { servers -> servers.uiState.until { it.account != null } }

    @Test
    fun removingAnAccountTakesItsMailAndItsPasswordOffThePhone() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.twoAccounts(server)
            val session = mail.shown()
            val (bea, ada) = session.uiState.value.accounts.map { it.id }
            session.isInStep(ada)
            assertEquals("secret", place.passwords.load(ada))
            var isTold = false
            val page = AccountViewModel(mail, session, ada) { isTold = true }
            page.askToRemove()
            assertEquals(AccountRemoval(0u, 0u), page.uiState.until { it.removal != null }.removal)
            page.remove(false)
            assertNull(page.uiState.value.removal)
            assertEquals(2, mail.read { it.accounts() }.size)

            page.remove(true)
            session.uiState.until { state -> state.accounts.map { it.id } == listOf(bea) }
            eventually { isTold }
            assertNull("its password", place.passwords.load(ada))
            assertEquals(Phase.SignedIn, session.uiState.value.phase)
            mail.read { store ->
                assertEquals(listOf(bea), store.accounts().map { it.id })
                assertTrue(store.folders().none { it.account == ada })
                assertThrows(MailException::class.java) { store.accountDetails(ada) }
            }
            eventually { server.imapClients == 0 }
            session.isOnScreen(false)
        }
    }

    /** The app can be ended between the mail and the password. */
    @Test
    fun aPasswordWithoutItsAccountIsRemovedWithTheNextStart() = onMain {
        FakeMailServer("secret").use { server ->
            val account = place.open().signIn("bea@example.org", "secret", server.servers)
            place.passwords.save(account + 1u, "left")
            place.open().read {}
            assertEquals(listOf("secret", null), listOf(account, account + 1u).map(place.passwords::load))
        }
    }

    @Test
    fun withoutItsLastAccountTheAppWelcomesAgain() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            val account = mail.signedIn(server)
            val session = mail.shown()
            session.isInStep(account)
            session.remove(account)
            assertEquals(Phase.SignedOut, session.uiState.value.phase)
            assertNull(place.passwords.load(account))
            assertEquals(emptyMap<ULong, Link>(), session.uiState.value.links)
            // Another one can be added right away.
            assertEquals(1, mail.signIn("ada@example.net", "secret", server.servers).let { mail.read { it.accounts() } }.size)
            session.isOnScreen(false)
        }
    }

    /** The notice about a message on its way goes with its account, and the other goes out. */
    @Test
    fun whatIsBeingSentFromAnotherAccountStays() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.twoAccounts(server)
            val (bea, ada) = mail.read { it.accounts() }.map { it.id }
            val drafts = listOf(bea, ada).map { mail.sendFrom(it) }
            assertEquals(drafts.toSet(), mail.sending.value.keys)
            assertEquals(AccountRemoval(0u, 1u), mail.read { it.accountRemoval(bea) })
            mail.removeAccount(bea)
            assertEquals(drafts.drop(1).toSet(), mail.sending.value.keys)
            mail.shown().run {
                eventually { server.sent.size == 1 }
                isOnScreen(false)
            }
        }
    }

    @Test
    fun aMessageThatCameBackGoesWithItsAccount() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.twoAccounts(server)
            val (bea, ada) = mail.read { it.accounts() }.map { it.id }
            val session = mail.shown()
            session.isInStep(ada)
            val draft = mail.sendFrom(ada, "refused@example.org")
            assertEquals(listOf(draft to ada), mail.unsent.until { it.isNotEmpty() }.map { it.draft to it.account })
            session.remove(bea)
            assertEquals(1, mail.unsent.value.size)
            session.remove(ada)
            assertTrue(mail.unsent.value.isEmpty())
            session.isOnScreen(false)
        }
    }

    @Test
    fun whatIsLostWithAnAccountIsSaidFirst() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        fun said(drafts: ULong, toSend: ULong) = AccountRemoval(drafts, toSend).words.joinToString(" ") { it.text(context) }
        val words = "Its mail is deleted from this phone and its password from Android's keystore. The mail on the server stays."
        assertEquals(words, said(0u, 0u))
        assertEquals("$words A draft that is only on this phone is deleted too. 2 messages that wait to be sent won't be sent.", said(1u, 2u))
        assertEquals("$words 3 drafts that are only on this phone are deleted too. A message that waits to be sent won't be sent.", said(3u, 1u))
    }

    @Test
    fun serversChangeWhileTheirAccountSyncs() = onMain {
        FakeMailServer("secret").use { server ->
            server.inbox += "Thursday"
            val mail = place.open()
            val account = mail.signedIn(server)
            val session = mail.shown()
            session.isInStep(account)
            val servers = mail.serversOf(account, session)
            assertEquals("", servers.fields.password.typed)
            assertEquals("127.0.0.1", servers.fields.servers.imapHost)
            assertEquals("${server.servers.imapPort}", servers.fields.servers.imapPort)

            // Someone else there is another mailbox, which can't change under a sync. The kept password is used.
            servers.fields.username.setTextAndPlaceCursorAtEnd("beatrice")
            servers.saved()
            assertNull(servers.uiState.value.failure)
            assertTrue(servers.uiState.value.isSaved)
            assertEquals("secret", place.passwords.load(account))
            assertEquals("beatrice", mail.read { it.accountDetails(account) }.servers.username)
            session.isInStep(account)
            eventually { mail.read { store -> store.folders().any { it.account == account } } }
            session.isOnScreen(false)
        }
    }

    @Test
    fun aRefusedPasswordIsSaidByItsFieldAndNotKept() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            val account = mail.signedIn(server)
            val session = mail.shown()
            session.isInStep(account)
            val servers = mail.serversOf(account, session)
            servers.fields.password.setTextAndPlaceCursorAtEnd("wrong")
            servers.saved()
            val context = InstrumentationRegistry.getInstrumentation().targetContext
            assertTrue(servers.uiState.value.words(Field.PASSWORD)!!.text(context).startsWith("127.0.0.1 refused this password."))
            assertNull(servers.uiState.value.words(null))
            assertFalse(servers.uiState.value.isSaved)
            assertEquals("secret", place.passwords.load(account))
            servers.fields.smtpPort.setTextAndPlaceCursorAtEnd("port")
            servers.saved()
            assertNotNull(servers.uiState.value.words(Field.SMTP_PORT))
            assertNull(servers.uiState.value.words(Field.PASSWORD))
            // It goes on with what it has.
            session.isInStep(account)
            assertEquals(1, server.imapClients.coerceAtMost(1))
            session.isOnScreen(false)
        }
    }

    @Test
    fun aNewPasswordIsKeptOnceTheServersTookIt() = onMain {
        FakeMailServer("secret").use { server ->
            val mail = place.open()
            val account = mail.signedIn(server)
            server.password = "changed"
            val session = mail.shown()
            session.uiState.until { account in it.refusals }
            val page = AccountViewModel(mail, session, account) {}
            page.testConnection()
            assertTrue(page.uiState.until { it.connection is Connection.Failed || it.connection == Connection.Works }.connection is Connection.Failed)
            val servers = mail.serversOf(account, session)
            servers.fields.password.setTextAndPlaceCursorAtEnd("changed")
            servers.saved()
            assertEquals("changed", place.passwords.load(account))
            assertEquals("", servers.fields.password.typed)
            assertTrue(session.uiState.value.refusals.isEmpty())
            page.testConnection()
            page.uiState.until { it.connection == Connection.Works }
            session.isInStep(account)
            session.isOnScreen(false)
        }
    }

    @Test
    fun anAccountWithoutAPasswordAsksForOne() = onMain {
        val mail = place.open(samples = 5u)
        val session = mail.shown()
        val account = session.uiState.value.accounts.single().id
        val servers = mail.serversOf(account, session)
        servers.saved()
        assertEquals("Enter the app password.", servers.uiState.value.words(Field.PASSWORD)!!.text(InstrumentationRegistry.getInstrumentation().targetContext))
        session.isOnScreen(false)
    }

    @Test
    fun aNameIsKeptAsItWasTypedLast() = onMain {
        val mail = place.open(samples = 5u)
        val session = mail.shown()
        val account = session.uiState.value.accounts.single().id
        suspend fun kept() = mail.read { it.accountDetails(account) }.name
        val first = kept()
        val page = AccountViewModel(mail, session, account) {}
        eventually { page.name.typed == first }
        for (typed in listOf("Be", first, "Bea", "Beat", "Beatrice")) page.name.setTextAndPlaceCursorAtEnd(typed)
        eventually { kept() == "Beatrice" }
        session.uiState.until { it.accounts.single().person.name == "Beatrice" }
        page.name.setTextAndPlaceCursorAtEnd(first)
        eventually { kept() == first }
        page.viewModelScope.cancel()
        session.isOnScreen(false)
    }

    @Test
    fun aPhotoShowsWhereverTheAccountIsDrawnAndIsKept() = onMain {
        val mail = place.open(samples = 5u)
        val session = mail.shown()
        val account = session.uiState.value.accounts.single().id
        assertTrue(session.uiState.value.photos.isEmpty())
        val page = AccountViewModel(mail, session, account) {}
        page.usePhoto(ImageDecoder.createSource(ByteBuffer.wrap(picture(300, 200))))
        assertEquals(176 to 176, session.uiState.until { it.photos.isNotEmpty() }.photos.getValue(account).run { width to height })
        assertTrue(SessionViewModel(mail).uiState.until { it.phase == Phase.SignedIn }.photos.containsKey(account))
        page.removePhoto()
        session.uiState.until { it.photos.isEmpty() }
        page.usePhoto(ImageDecoder.createSource(ByteBuffer.wrap("no picture".toByteArray())))
        assertEquals("Merle can't open this picture. Pick another one.", mail.nextTold().text(InstrumentationRegistry.getInstrumentation().targetContext))
        session.isOnScreen(false)
    }

    @Test
    fun aPictureIsCutToTheSquareInItsMiddle() {
        for ((width, height) in listOf(400 to 200, 200 to 400, 2000 to 90)) {
            val cut = squarePhoto(ImageDecoder.createSource(ByteBuffer.wrap(picture(width, height)))).let { BitmapFactory.decodeByteArray(it, 0, it.size) }
            assertEquals(176 to 176, cut.width to cut.height)
            // Red at the ends is cut off, and the blue in the middle fills it.
            for ((x, y) in listOf(3 to 3, 172 to 172, 88 to 88)) assertEquals("$width x $height at $x, $y", Color.BLUE, cut.getPixel(x, y))
        }
        assertThrows(Exception::class.java) { squarePhoto(ImageDecoder.createSource(ByteBuffer.wrap(picture(1, 200)))) }
    }

    /** Blue, with red where a square of its middle doesn't reach. */
    private fun picture(width: Int, height: Int): ByteArray {
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val short = minOf(width, height)
        Canvas(bitmap).run {
            drawColor(Color.RED)
            drawRect((width - short) / 2f, (height - short) / 2f, (width + short) / 2f, (height + short) / 2f, Paint().apply { color = Color.BLUE })
        }
        return ByteArrayOutputStream().also { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
    }
}
