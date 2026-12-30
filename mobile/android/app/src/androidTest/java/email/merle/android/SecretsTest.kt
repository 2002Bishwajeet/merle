package email.merle.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.data.Passwords
import email.merle.android.data.StoreKey
import java.io.File
import java.security.GeneralSecurityException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class SecretsTest {
    @get:Rule val place = TestMail()

    @Test
    fun theStoresKeyIsTheSameAgainAndIsNotInItsFile() {
        val file = File(place.directory, "key")
        val key = StoreKey(file).load()
        assertEquals(32, key.size)
        assertArrayEquals(key, StoreKey(file).load())
        assertFalse(file.readBytes().toList().windowed(key.size).contains(key.toList()))
    }

    @Test
    fun aSealedKeyThatCannotBeOpenedIsAnErrorAndStays() = onMain {
        val file = File(place.directory, "key")
        StoreKey(file).load()
        val damaged = file.readBytes().also { it[it.size - 1] = (it.last() + 1).toByte() }
        file.writeBytes(damaged)
        assertThrows(GeneralSecurityException::class.java) { StoreKey(file).load() }
        val refused = runCatching { MailRepository(place.directory, place.passwords).read { it.accounts() } }
        assertEquals(true, refused.isFailure)
        assertArrayEquals(damaged, file.readBytes())
        assertFalse(File(place.directory, "mail.db").exists())
    }

    @Test
    fun aPasswordIsKeptReplacedAndRemovedByAccount() {
        val passwords = place.passwords
        assertNull(passwords.load(1u))
        passwords.save(1u, "first")
        passwords.save(2u, "other")
        passwords.save(1u, "sécond")
        assertEquals("sécond", Passwords(place.directory, "test-password-key").load(1u))
        assertFalse(File(place.directory, "password-1").readBytes().decodeToString().contains("cond"))
        passwords.remove(1u)
        assertNull(passwords.load(1u))
        assertEquals("other", passwords.load(2u))
        passwords.removeAll()
        assertNull(passwords.load(2u))
    }

    @Test
    fun aPasswordThatCannotBeOpenedIsAskedForAgain() {
        place.passwords.save(1u, "sealed")
        File(place.directory, "password-1").run { writeBytes(readBytes().also { it[it.size - 1] = (it.last() + 1).toByte() }) }
        assertNull(place.passwords.load(1u))
        place.passwords.save(1u, "typed again")
        assertEquals("typed again", place.passwords.load(1u))
    }

    @Test
    fun aStoreWithoutAccountsForgetsPasswordsAndOneWithAnAccountKeepsThem() = onMain {
        place.passwords.save(1u, "left behind")
        val account = place.open(samples = 1u).read { it.accounts().single().id }
        assertNull(place.passwords.load(1u))
        place.passwords.save(account, "in use")
        place.open().read { it.accounts() }
        assertEquals("in use", place.passwords.load(account))
    }
}
