package email.merle.android.data

import android.content.Context
import android.content.Intent
import java.io.File

/** The mail of this phone. */
@Suppress("UNUSED_PARAMETER")
fun mailOnThisPhone(context: Context, intent: Intent) =
    MailRepository(File(context.noBackupFilesDir, "mail"), copies = FileCopies(context), notifications = Notifications(context), plan = { plan(it, context) })
