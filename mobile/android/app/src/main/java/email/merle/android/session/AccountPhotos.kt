package email.merle.android.session

import android.graphics.BitmapFactory
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import email.merle.android.data.MailRepository
import email.merle.core.MailAccount

/** What those of [accounts] that have a photo are drawn with. */
suspend fun MailRepository.photos(accounts: List<MailAccount>): Map<ULong, ImageBitmap> = read { store ->
    accounts.mapNotNull { (account) ->
        store.accountPhoto(account)?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }?.let { account to it.asImageBitmap() }
    }.toMap()
}
