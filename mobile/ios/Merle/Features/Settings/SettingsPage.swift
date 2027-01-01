/// The pages of Settings.
enum SettingsPage: Hashable {
    case all, inbox, appearance, notifications, about, licences
    case account(UInt64)
    case servers(UInt64)
}
