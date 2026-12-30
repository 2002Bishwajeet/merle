package email.merle.android

import android.content.ContentProvider
import android.content.ContentResolver
import android.content.ContentValues
import android.content.pm.ProviderInfo
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.data.PickedFile
import email.merle.android.data.SavedFile
import java.io.File
import java.io.FileNotFoundException
import java.util.concurrent.CountDownLatch

/**
 * An app whose files, those in [directory], are picked. It doesn't name [NAMELESS], and what is asked for once it
 * [stalls] comes when that is [over][CountDownLatch.countDown].
 */
class OtherApp(private val directory: File) : ContentProvider() {
    private val resolver = ContentResolver.wrap(
        apply { attachInfo(InstrumentationRegistry.getInstrumentation().targetContext, ProviderInfo().also { it.authority = "other" }) },
    )

    @Volatile private var hold = CountDownLatch(0)

    @Volatile var isAskedToDelete = false
        private set

    fun stalls() = CountDownLatch(1).also { hold = it }

    fun picked(name: String) = PickedFile(resolver, Uri.Builder().scheme("content").authority("other").appendPath(name).build())

    fun picked(name: String, content: ByteArray) = picked(name).also { File(directory, name).writeBytes(content) }

    override fun query(uri: Uri, projection: Array<String>?, selection: String?, selectionArgs: Array<String>?, sortOrder: String?): Cursor {
        if (uri.lastPathSegment == NAMELESS) throw SecurityException("no longer yours to read")
        return MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME)).apply { addRow(arrayOf(uri.lastPathSegment)) }
    }

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        hold.await()
        val file = File(directory, checkNotNull(uri.lastPathSegment))
        if (!file.exists()) throw FileNotFoundException(file.name)
        return ParcelFileDescriptor.open(file, ParcelFileDescriptor.parseMode(mode))
    }

    /** An empty file of this app for another to fill, as when the user picks where to save. */
    fun created(name: String) = SavedFile(resolver, Uri.Builder().scheme("content").authority("other").appendPath(name).build()).also { File(directory, name).createNewFile() }

    /** Deletes a document, the only thing asked for this way. */
    override fun call(method: String, arg: String?, extras: Bundle?): Bundle {
        isAskedToDelete = true
        hold.await()
        @Suppress("DEPRECATION") val uri = extras?.getParcelable<Uri>("uri")
        File(directory, checkNotNull(uri?.lastPathSegment)).delete()
        return Bundle.EMPTY
    }

    override fun onCreate() = true

    override fun getType(uri: Uri) = null

    override fun insert(uri: Uri, values: ContentValues?) = null

    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<String>?) = 0

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<String>?) = 0

    companion object {
        const val NAMELESS = "nameless"
    }
}
