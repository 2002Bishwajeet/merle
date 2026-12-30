package email.merle.android.navigation

import kotlinx.serialization.Serializable

@Serializable
data object MailListRoute

/** The ids are the store's, which navigation can't carry unsigned. */
@Serializable
data class ReaderRoute(val folder: Long, val thread: Long)

/** Writing a new message. */
@Serializable
data object WriteRoute

/** Going on with a message being written, which wasn't sent because of [refusal] if there is one. */
@Serializable
data class DraftRoute(val draft: Long, val refusal: String? = null)

/** Going on with a conversation of Drafts, perhaps begun elsewhere. */
@Serializable
data class SavedDraftRoute(val folder: Long, val thread: Long)

/** Answering [message]; [kind] is the place of the `AnswerKind`. */
@Serializable
data class AnswerRoute(val message: Long, val kind: Int)
