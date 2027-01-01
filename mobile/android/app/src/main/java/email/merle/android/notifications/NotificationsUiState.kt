package email.merle.android.notifications

import androidx.compose.runtime.Immutable
import email.merle.android.data.Words
import email.merle.core.NoticeSettings

@Immutable
data class NotificationsUiState(
    /** Null until they are read. */
    val settings: NoticeSettings? = null,
    /** Whether the system lets the app show any. */
    val isAllowed: Boolean = false,
    /** While the system asks. */
    val isAsking: Boolean = false,
    /** The answer was no. */
    val wasRefused: Boolean = false,
    val failure: Words? = null,
) {
    val isOn: Boolean get() = isAsking || settings?.on == true && isAllowed

    /** Whether they would be on if the system let them. */
    val isRefused: Boolean get() = !isAllowed && !isAsking && (wasRefused || settings?.on == true)
}
