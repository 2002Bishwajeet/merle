package email.merle.android.reader

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.content.FileProvider

/** Has another app open [ready], or shows the user the apps to share it with. False when none can. */
fun Context.handOver(ready: ReadyFile): Boolean {
    val uri = FileProvider.getUriForFile(this, "$packageName.files", ready.copy)
    if (!ready.isShared) {
        return start(Intent(Intent.ACTION_VIEW).setDataAndTypeAndNormalize(uri, ready.file.contentType).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
    }
    val shared = Intent(Intent.ACTION_SEND).setType(ready.file.contentType).putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    shared.clipData = ClipData.newUri(contentResolver, ready.file.name, uri)
    return start(Intent.createChooser(shared, null))
}

/** Opens [url] outside the app. False when no app can. */
fun Context.browse(url: Uri): Boolean = start(Intent(Intent.ACTION_VIEW, url).addCategory(Intent.CATEGORY_BROWSABLE))

private fun Context.start(intent: Intent): Boolean = try {
    startActivity(intent)
    true
} catch (_: ActivityNotFoundException) {
    false
}
