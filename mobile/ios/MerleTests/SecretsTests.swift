import Foundation
import Testing

@testable import Merle

struct SecretsTests {
    private let service = "email.merle.tests.\(UUID().uuidString)"

    @Test func theStoresKeyIsMadeOnceAndThenKept() throws {
        let item = KeychainItem(service: service, account: "default")
        defer { try? item.remove() }
        let key = try StoreKey.load(from: item)
        #expect(key.count == 32)
        #expect(try StoreKey.load(from: item) == key)
    }

    /// With a new key the mail that is there could never be opened again.
    @Test func aKeyThatCannotBeReadIsNeverReplaced() throws {
        let item = KeychainItem(service: service, account: "default")
        defer { try? item.remove() }
        // It is there, but its secret doesn't come.
        let kept: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: "default", kSecUseDataProtectionKeychain: true,
        ]
        #expect(SecItemAdd(kept as CFDictionary, nil) == errSecSuccess)
        #expect(throws: KeychainItem.Failure.self) { try StoreKey.load(from: item) }
        #expect(throws: KeychainItem.Failure.self) { try item.read() }
    }

    @Test func aPasswordIsKeptReplacedAndRemovedByAccount() throws {
        let passwords = Passwords(service: service)
        defer { try? passwords.removeAll() }
        #expect(try passwords.load(1) == nil)
        try passwords.save("first", for: 1)
        try passwords.save("other", for: 2)
        try passwords.save("second", for: 1)
        #expect(try passwords.load(1) == "second")
        try passwords.remove(1)
        #expect(try passwords.load(1) == nil)
        #expect(try passwords.load(2) == "other")
        try passwords.removeAll()
        #expect(try passwords.load(2) == nil)
    }

    @Test func aStoreWithoutAccountsForgetsPasswordsOfAnEarlierInstall() async throws {
        let passwords = Passwords(service: service)
        try passwords.save("left behind", for: 1)
        let place = URL.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        let mail = try Mail(directory: place, key: Data(count: 32), passwords: passwords)
        #expect(try passwords.load(1) == nil)
        try await mail.addSamples(1)
        let account = try #require(try await mail.accounts().first).id
        try passwords.save("in use", for: account)
        // An account whose removal was cut short.
        try passwords.save("removed", for: account + 1)
        _ = try Mail(directory: place, key: Data(count: 32), passwords: passwords)
        #expect(try passwords.load(account) == "in use")
        #expect(try passwords.load(account + 1) == nil)
        try passwords.removeAll()
    }

    @Test func theStoreStaysOutOfBackups() async throws {
        let place = URL.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        _ = try Mail(directory: place, key: Data(count: 32), passwords: Passwords(service: service))
        #expect(try place.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup == true)
    }
}
