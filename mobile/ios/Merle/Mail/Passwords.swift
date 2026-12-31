import Foundation

/// The accounts' passwords, by the store's id of the account.
struct Passwords: Sendable {
    var service = "email.merle.password"

    func load(_ account: UInt64) throws -> String? {
        try item(account).read().map { String(decoding: $0, as: UTF8.self) }
    }

    func save(_ password: String, for account: UInt64) throws { try item(account).save(Data(password.utf8)) }

    func remove(_ account: UInt64) throws { try item(account).remove() }

    /// The Keychain outlives a deleted app, and an account whose removal was cut short: only the passwords of `accounts`
    /// are of use.
    func removeAll(but accounts: [UInt64] = []) throws {
        let kept = Set(accounts.map(String.init))
        for account in try KeychainItem(service: service, account: nil).accounts() where !kept.contains(account) {
            try KeychainItem(service: service, account: account).remove()
        }
    }

    private func item(_ account: UInt64) -> KeychainItem { KeychainItem(service: service, account: String(account)) }
}
