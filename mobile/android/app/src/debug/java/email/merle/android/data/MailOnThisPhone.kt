package email.merle.android.data

import android.content.Context
import android.content.Intent
import email.merle.core.MailStore
import java.io.File

/**
 * The mail of this phone. A debug build started with `--ei samples 10000` has made-up mail in a store of its own, and
 * with `--es store name` it starts on an empty one of that name.
 */
fun mailOnThisPhone(context: Context, intent: Intent): MailRepository {
    val samples = intent.getIntExtra("samples", 0).coerceAtLeast(0)
    val name = intent.getStringExtra("store")?.let { File(it).name } ?: "samples".takeIf { samples > 0 }
    val notifications = Notifications(context)
    val plan = { plan: CheckPlan -> plan(plan, context) }
    if (name == null) return MailRepository(File(context.noBackupFilesDir, "mail"), copies = FileCopies(context), notifications = notifications, plan = plan)
    val directory = File(context.cacheDir, "stores/$name")
    val prepare = { store: MailStore -> if (samples > 0) store.addSampleMail(samples.toUInt()) }
    return MailRepository(directory, Passwords(directory, "test-password-key"), prepare = prepare, copies = FileCopies(context), notifications = notifications, plan = plan)
}
