package email.merle.android

import android.content.ContentProvider
import android.content.ContentResolver
import android.content.ContentValues
import android.content.pm.ProviderInfo
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.data.PickedFile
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
        return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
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
