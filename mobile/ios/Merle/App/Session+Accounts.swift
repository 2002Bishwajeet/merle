import Foundation

/// Adding, changing and removing an account, and a password the server no longer takes.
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
        await list.readPhotos()
        await list.openInbox(of: account)
    }

    /// Has `account` send its mail as `name`, or as its address without one.
    func rename(_ account: UInt64, to name: String) async throws {
        guard let list else { return }
        try await list.mail.settings { try $0.renameAccount(account: account, name: name) }
        list.accounts = try await list.mail.accounts()
    }

    func setPhoto(_ png: Data?, of account: UInt64) async throws {
        guard let list else { return }
        try await list.mail.settings { try $0.setAccountPhoto(account: account, png: png) }
        await list.readPhotos()
    }

    /// Signs in with the password this phone has. A sync that was refused goes on when it works.
    func testConnection(of account: UInt64) async throws {
        guard let list else { return }
        try await list.mail.testConnection(of: account)
        if refusals[account] != nil {
            accepted(account)
            restart(account)
        }
    }

    func changeServers(of account: AccountDetails, password: String, to form: ServerForm) async throws {
        guard let list else { return }
        let gone = try await alone(with: account.id) { try await list.mail.changeServers(of: account, password: password, to: form) }
        notices.takeAway(gone.map(String.init))
        accepted(account.id)
        await list.refresh()
    }

    /// Takes `account`, its mail, its password and its notices off this phone. Without another it is a new one again.
    func remove(_ account: UInt64) async throws {
        guard let list else { return }
        let gone = try await alone(with: account) { [self] in
            let gone = try await list.mail.remove(account)
            forget(account: account)
            return gone
        }
        let forgotten = await Task { try await list.mail.forgetPassword(of: account) }.result
        notices.takeAway(gone.map(String.init))
        await notices.takeAway(of: account)
        if self.list != nil { await list.openInbox(of: list.accounts.count == 1 ? list.accounts[0].id : nil) }
        try forgotten.get()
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
