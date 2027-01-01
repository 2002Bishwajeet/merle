package email.merle.android.settings

import androidx.compose.runtime.Immutable
import email.merle.core.Appearance

/** What holds for every account. */
@Immutable
data class SettingsUiState(
    val appearance: Appearance = Appearance.SYSTEM,
    val hidesMail: Boolean = false,
    /** How long a message can be undone; null until it is read. */
    val undoSeconds: UInt? = null,
)
