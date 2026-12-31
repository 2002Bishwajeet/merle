package email.merle.android.data

import android.util.AtomicFile
import java.io.File
import java.io.FileNotFoundException
import java.util.Properties

/** What the app remembers beside the mail, in groups. None of it is secret: its [file] isn't sealed. */
class Preferences(file: File) {
    private val file = AtomicFile(file)

    @Synchronized
    fun load(group: String): Map<String, String> =
        read().entries.filter { "${it.key}".startsWith("$group.") }.associate { "${it.key}".removePrefix("$group.") to "${it.value}" }

    /** Puts [values] in place of all that was in [group]. */
    @Synchronized
    fun save(group: String, values: Map<String, String>) {
        val all = read()
        all.keys.removeAll { "$it".startsWith("$group.") }
        for ((name, value) in values) all["$group.$name"] = value
        val stream = file.startWrite()
        try {
            all.store(stream, null)
            file.finishWrite(stream)
        } catch (error: Exception) {
            file.failWrite(stream)
            throw error
        }
    }

    private fun read() = Properties().apply {
        try {
            file.openRead().use(::load)
        } catch (_: FileNotFoundException) {
            // Nothing is remembered yet.
        }
    }
}
