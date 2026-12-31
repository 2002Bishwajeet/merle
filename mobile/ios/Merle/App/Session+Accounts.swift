import Foundation

/// Adding an account, and a password the server no longer takes.
extension Session {
    func addAccount() {
        guard let mail = list?.mail else { return }
        adding = SignIn(mail: mail, isAdding: true) { [weak self] in try await self?.added($0) }
    }

    /// The mail of `account` shows as soon as its sign-in is closed.
    func added(_ account: UInt64) async throws {
        guard let list else { return }
        list.accounts = try await list.mail.accounts()
        accepted(account)
        restart(account)
        await list.refresh()
        await list.openInbox(of: account)
    }

    func signInAgain(_ account: UInt64, password: String) async throws {
        guard let list else { return }
        try await list.mail.signIn(again: account, password: password)
        accepted(account)
        restart(account)
    }

    /// Keeps the day of the first refusal, and has VoiceOver say it once.
    func refused(_ account: UInt64) {
        guard refusals[account] == nil else { return }
        refusals[account] = .now
        if let words = refusal(of: account) { announce(words) }
    }

    /// The server took the password.
    func accepted(_ account: UInt64) { if refusals[account] != nil { refusals[account] = nil } }

    /// "The server refused the password on Wednesday. Nothing new comes in until it's updated."
    func refusal(of account: UInt64) -> String? {
        guard let day = refusals[account]?.dayInSentence, let list else { return nil }
        guard list.accounts.count > 1, let email = list.accounts.first(where: { $0.id == account })?.person.email else {
            return String(localized: "The server refused the password \(day). Nothing new comes in until it's updated.")
        }
        return String(localized: "The server refused the password of \(email) \(day). Nothing new comes in until it's updated.")
    }
}
