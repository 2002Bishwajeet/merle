package email.merle.android.data

import java.io.File
import java.security.SecureRandom

/** The key of the mail store: random bytes, sealed in [file]. */
class StoreKey(file: File) {
    private val sealed = SealedFile(file, "store-key")

    /** The key made on first use. A sealed key that can't be opened is an error: a new one couldn't open the store. */
    fun load(): ByteArray = sealed.read() ?: ByteArray(32).also(SecureRandom()::nextBytes).also(sealed::write)
}
