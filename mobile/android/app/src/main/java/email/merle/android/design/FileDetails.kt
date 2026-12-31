package email.merle.android.design

import android.content.Context
import android.text.format.Formatter
import email.merle.android.R
import email.merle.core.AttachedFile
import email.merle.core.FileKind

/** "PDF, 84 KB", by the end of the [name], and "File, 84 KB" for one without. */
fun fileDetails(context: Context, name: String, size: ULong): String =
    "${name.substringAfterLast('.', "").uppercase().ifEmpty { context.getString(R.string.file) }}, ${fileSize(context, size)}"

/** "PDF, 84 KB", or "Picture, 84 KB". */
fun fileDetails(context: Context, file: AttachedFile): String =
    if (file.kind == FileKind.IMAGE) "${context.getString(R.string.picture)}, ${fileSize(context, file.size)}" else fileDetails(context, file.name, file.size)

fun fileSize(context: Context, bytes: ULong): String = Formatter.formatShortFileSize(context, bytes.toLong())
