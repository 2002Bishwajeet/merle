package email.merle.android.data

import android.content.ContentResolver
import android.net.Uri
import android.provider.OpenableColumns
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException

/** A file or photo picked from another app, which only that app can read. */
class PickedFile(private val resolver: ContentResolver, private val uri: Uri) {
    /** As the other app names it, which may be with the folders it is in. */
    val name: String
        get() {
            val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
            return (name ?: uri.lastPathSegment).orEmpty().substringAfterLast('/').ifEmpty { "file" }
        }

    fun copyTo(file: File) {
        val input = try {
            resolver.openInputStream(uri)
        } catch (error: SecurityException) {
            throw IOException(error)
        } ?: throw FileNotFoundException(uri.toString())
        input.use { from -> file.outputStream().use(from::copyTo) }
    }
}
