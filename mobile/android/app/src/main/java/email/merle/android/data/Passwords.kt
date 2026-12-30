package email.merle.android.data

import java.io.File
import java.security.GeneralSecurityException

private const val PREFIX = "password-"

/** The accounts' passwords, sealed in [directory] by the store's id of the account. */
class Passwords(private val directory: File, private val alias: String = "password-key") {
    /** Null when none is kept or it can't be opened any more: either way its owner signs in again, which keeps a new one. */
    fun load(account: ULong): String? = try {
        SealedFile(file(account), alias).read()?.decodeToString()
    } catch (_: GeneralSecurityException) {
        null
    }

    fun save(account: ULong, password: String) = SealedFile(file(account), alias).write(password.encodeToByteArray())

    fun remove(account: ULong) = delete(file(account))

    fun removeAll() = directory.listFiles().orEmpty().filter { it.name.startsWith(PREFIX) }.forEach(::delete)

    private fun delete(file: File) = check(file.delete() || !file.exists()) { "${file.name} can't be deleted." }

    private fun file(account: ULong) = File(directory, "$PREFIX$account")
}
