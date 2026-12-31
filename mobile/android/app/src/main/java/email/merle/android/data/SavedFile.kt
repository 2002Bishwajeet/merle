package email.merle.android.data

import android.content.ContentResolver
import android.net.Uri
import android.provider.DocumentsContract
import java.io.File
import java.io.FileNotFoundException

/** The empty file the user had made where an attachment is to be saved. */
class SavedFile(private val resolver: ContentResolver, private val uri: Uri) {
    fun fill(copy: File) {
        val output = resolver.openOutputStream(uri, "w") ?: throw FileNotFoundException(uri.toString())
        output.use { to -> copy.inputStream().use { it.copyTo(to) } }
    }

    fun delete() {
        try {
            DocumentsContract.deleteDocument(resolver, uri)
        } catch (_: Exception) {
            // Not every app that keeps files lets one be deleted.
        }
    }
}
