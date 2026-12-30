package email.merle.android.design

import android.text.format.Formatter
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalContext

/** "PDF, 84 KB", by the end of the [name] unless its [kind] says it better. */
@Composable
fun fileDetails(name: String, size: ULong, kind: String = name.substringAfterLast('.', "").uppercase()): String =
    listOf(kind, fileSize(size)).filter(String::isNotEmpty).joinToString()

@Composable
fun fileSize(bytes: ULong): String = Formatter.formatShortFileSize(LocalContext.current, bytes.toLong())
