package email.merle.android.reader

import email.merle.android.data.Words
import email.merle.core.AttachedFile
import java.io.File

/** The attached [file] of a [message]. */
data class FileId(val message: ULong, val file: ULong)

/** How getting an attached file goes. */
sealed interface FileState {
    data class Getting(val written: ULong) : FileState

    data class Failed(val reason: Words) : FileState
}

/** A [copy] of [file] for another app to open, or for the user to share. */
data class ReadyFile(val copy: File, val file: AttachedFile, val isShared: Boolean)
