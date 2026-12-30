package email.merle.android.navigation

import kotlinx.serialization.Serializable

@Serializable
data object MailListRoute

/** The ids are the store's, which navigation can't carry unsigned. */
@Serializable
data class ReaderRoute(val folder: Long, val thread: Long)
