import Foundation

extension AccountRemoval {
    /// What goes for good with the account, and what stays.
    var words: String {
        [
            String(localized: "Its mail is deleted from this iPhone and its password from the keychain. The mail on the server stays."),
            drafts == 0 ? nil : drafts == 1
                ? String(localized: "A draft that is only on this iPhone is deleted too.")
                : String(localized: "\(drafts) drafts that are only on this iPhone are deleted too."),
            toSend == 0 ? nil : toSend == 1
                ? String(localized: "A message that waits to be sent won't be sent.")
                : String(localized: "\(toSend) messages that wait to be sent won't be sent."),
        ].compactMap(\.self).joined(separator: " ")
    }
}
