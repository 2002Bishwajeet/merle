package email.merle.android.settings

/** What can be done with the settings. */
sealed interface SettingsAction {
    data object Back : SettingsAction

    data class OpenAccount(val account: ULong) : SettingsAction

    data object AddAccount : SettingsAction

    data object OpenAppearance : SettingsAction

    data object OpenInbox : SettingsAction

    data object OpenNotifications : SettingsAction

    data object OpenAbout : SettingsAction

    data class SetUndoSeconds(val seconds: UInt) : SettingsAction

    data class HideMail(val hides: Boolean) : SettingsAction
}
