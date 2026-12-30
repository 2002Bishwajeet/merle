package email.merle.android.reader

import androidx.core.net.toUri
import email.merle.core.OpenedMessage
import email.merle.core.UnsubscribeOffer
import email.merle.core.UnsubscribeWay

/** How to leave the list this came from. A page is opened over TLS or not at all. */
val OpenedMessage.wayOut: UnsubscribeOffer?
    get() = unsubscribe?.takeIf { offer -> (offer.way as? UnsubscribeWay.Page)?.let { it.address.toUri().scheme.equals("https", ignoreCase = true) } ?: true }
