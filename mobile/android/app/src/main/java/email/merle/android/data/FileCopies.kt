package email.merle.android.data

import android.content.Context
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/** Copies of attached files for other apps to read, each in a folder of its own in [folder] so that it keeps its name. */
class FileCopies(private val folder: File) {
    /** Where the app's FileProvider reads them (res/xml/opened_files.xml). */
    constructor(context: Context) : this(File(context.cacheDir, "opened"))

    private val opened = ConcurrentHashMap.newKeySet<File>()

    /** The place for a copy called [name], in a folder that isn't there yet. */
    fun place(name: String): File = File(File(folder, UUID.randomUUID().toString()), name)

    fun delete(copy: File) {
        copy.parentFile?.deleteRecursively()
    }

    /** Has [copy] deleted when the user is back from the app that shows it. */
    fun lend(copy: File) {
        opened += copy
    }

    fun takeBack() = opened.toList().forEach { copy ->
        opened -= copy
        delete(copy)
    }

    fun deleteAll() {
        folder.deleteRecursively()
    }
}
