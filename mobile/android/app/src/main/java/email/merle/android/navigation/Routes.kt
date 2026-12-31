package email.merle.android.navigation

import email.merle.core.AnswerKind
import kotlinx.serialization.Serializable

@Serializable
data object MailListRoute

/** Searching, from [folder]. */
@Serializable
data class SearchRoute(val folder: Long?)

/** Reading a conversation, at [message] where that isn't its newest. The ids are the store's, which navigation can't carry unsigned. */
@Serializable
data class ReaderRoute(val folder: Long, val thread: Long, val message: Long? = null)

/** Writing a new message from [account]. */
@Serializable
data class WriteRoute(val account: Long)

/** Going on with a message being written; [isUndone] when that takes back its sending. */
@Serializable
data class DraftRoute(val draft: Long, val isUndone: Boolean = false)

/** Going on with [message] of a conversation of Drafts, or with its newest; perhaps begun elsewhere. */
@Serializable
data class SavedDraftRoute(val folder: Long, val thread: Long, val message: Long? = null)

/** Answering [message] of [account]. */
@Serializable
data class AnswerRoute(val message: Long, val kind: AnswerKind, val account: Long)

@Serializable
data object AddAccountRoute

/** The Inbox's tabs, and [TabRoute] one of them. */
@Serializable
data object TabsRoute

@Serializable
data class TabRoute(val tab: String)

@Serializable
data object SettingsRoute

/** One of the accounts, and [ServersRoute] its servers and password. */
@Serializable
data class AccountRoute(val account: Long)

@Serializable
data class ServersRoute(val account: Long)

@Serializable
data object AppearanceRoute

/** The Inbox's own settings. */
@Serializable
data object InboxSettingsRoute

@Serializable
data object NotificationsRoute

@Serializable
data object AboutRoute

@Serializable
data object LicencesRoute
