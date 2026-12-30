package email.merle.android.data

import android.content.Context
import email.merle.core.MailStore
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** The mail on this phone, open for as long as the app runs. Every call into the Rust side blocks, so none is made on the main thread. */
class MailRepository(context: Context) {
    private val directory = File(context.noBackupFilesDir, "mail")
    private val opening = Mutex()
    private var store: MailStore? = null
    private val changes = MutableSharedFlow<ULong>(extraBufferCapacity = 64)

    /** The conversations something was done to, as it is done. */
    val changed: SharedFlow<ULong> = changes.asSharedFlow()

    suspend fun <T> read(work: (MailStore) -> T): T = withContext(Dispatchers.IO) { work(opened()) }

    /** Does [work] to [thread] and says so, even when whoever asked for it is gone by then. */
    suspend fun <T> change(thread: ULong, work: (MailStore) -> T): T = read { store ->
        try {
            work(store)
        } finally {
            changes.tryEmit(thread)
        }
    }

    private suspend fun opened(): MailStore = opening.withLock {
        store ?: run {
            directory.mkdirs()
            MailStore.open(File(directory, "mail.db").path, StoreKey(File(directory, "key")).load()).also(::addSampleMail).also { store = it }
        }
    }
}
