package email.merle.android

import android.app.Application
import android.content.Intent
import androidx.annotation.VisibleForTesting
import email.merle.android.data.MailRepository
import email.merle.android.data.mailOnThisPhone

class MerleApplication : Application() {
    @VisibleForTesting var mail: MailRepository? = null

    /** The one store of this process, as the activity that asks first was started. */
    @Synchronized
    fun mail(intent: Intent = Intent()): MailRepository = mail ?: mailOnThisPhone(this, intent).also { mail = it }
}
