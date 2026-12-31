package email.merle.android.reader

import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.SavedFile
import email.merle.android.data.Words
import email.merle.android.data.words
import email.merle.core.AttachedFile
import email.merle.core.FileDownload
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** How often the bytes of a file on its way are looked at. One that is here sooner shows nothing of it. */
private const val BETWEEN_LOOKS = 200L

/** Gets the files of a conversation for other apps, as long as [scope] lasts; one being saved goes on after that. [reopen] is told of an email whose file is on this phone now. */
class AttachedFiles(
    private val mail: MailRepository,
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<ReaderUiState>,
    private val reopen: suspend (ULong) -> Unit,
) {
    private val jobs = mutableMapOf<FileId, Job>()
    private val saving = CoroutineScope(scope.coroutineContext + SupervisorJob())

    /** Gets [file] for the app that opens such files. A program would run, so it is never handed to one. */
    fun open(message: ULong, file: AttachedFile) {
        if (file.opens) get(message, file) { copy -> ready(ReadyFile(copy, file, isShared = false)) }
    }

    fun share(message: ULong, file: AttachedFile) = get(message, file) { copy -> ready(ReadyFile(copy, file, isShared = true)) }

    private fun ready(file: ReadyFile): Boolean {
        state.update { it.copy(ready = it.ready + file) }
        return true
    }

    /** Fills [to], which goes again when the file can't be got. */
    fun save(message: ULong, file: AttachedFile, to: SavedFile) {
        var isSaved = false
        get(message, file, saving, { if (!isSaved) withContext(Dispatchers.IO) { to.delete() } }) { copy ->
            withContext(Dispatchers.IO) { to.fill(copy) }
            isSaved = true
            mail.tell(Words.Own(R.string.saved, Words.Said(file.name)))
            false
        }
    }

    fun stop(id: FileId) {
        jobs.remove(id)?.cancel()
        show(id, null)
    }

    /** Another app has [file] now. One it only shows goes when the user is back. */
    fun handedOver(file: ReadyFile) {
        if (!file.isShared) mail.lend(file.copy)
        state.update { it.copy(ready = it.ready - file) }
    }

    /** Has what no app got go like a file one was done with. */
    fun leave() {
        for (file in state.value.ready) mail.lend(file.copy)
        state.update { it.copy(ready = emptyList()) }
    }

    /** Gets a copy of [file] to [use], which says whether it kept it, unless one is on its way. Then does what is to be done once it [ended]. */
    private fun get(message: ULong, file: AttachedFile, within: CoroutineScope = scope, ended: suspend () -> Unit = {}, use: suspend (File) -> Boolean) {
        val id = FileId(message, file.id)
        val account = state.value.folder?.account
        if (account == null || jobs[id]?.isActive == true) {
            within.launch { ended() }
            return
        }
        show(id, null)
        jobs[id] = within.launch {
            try {
                val copy = mail.place(file)
                var isKept = false
                try {
                    if (!fetch(id, file, account, copy)) return@launch
                    show(id, null)
                    isKept = use(copy)
                    if (!file.here) reopen(message)
                } finally {
                    withContext(NonCancellable) {
                        if (!isKept) mail.delete(copy)
                        ended()
                    }
                }
            } catch (error: Exception) {
                // One that was stopped has nothing to say in a row that may be another's by now.
                ensureActive()
                if (scope.isActive) show(id, FileState.Failed(error.words)) else mail.tell(error.words)
            }
        }
    }

    private suspend fun fetch(id: FileId, file: AttachedFile, account: ULong, to: File): Boolean = coroutineScope {
        val progress = withContext(Dispatchers.Default) { FileDownload() }
        val watching = launch {
            while (true) {
                delay(BETWEEN_LOOKS)
                show(id, FileState.Getting(withContext(Dispatchers.Default) { progress.written() }))
            }
        }
        try {
            mail.copy(file, id.message, account, to, progress)
        } finally {
            withContext(NonCancellable + Dispatchers.Default) {
                watching.cancelAndJoin()
                progress.close()
            }
        }
    }

    private fun show(id: FileId, its: FileState?) = state.update { it.copy(files = if (its == null) it.files - id else it.files + (id to its)) }
}
