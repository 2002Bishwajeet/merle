package email.merle.android

import android.app.Application
import email.merle.android.data.MailRepository

class MerleApplication : Application() {
    val mail by lazy { MailRepository(this) }
}
