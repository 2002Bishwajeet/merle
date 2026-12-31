import Foundation
import Security

/// A secret in the Keychain: it can be read once the phone was unlocked, and never leaves it, not even in a backup.
struct KeychainItem {
    struct Failure: LocalizedError {
        let status: OSStatus

        var errorDescription: String? {
            let reason = SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)"
            return String(localized: "Merle can't use this phone's Keychain: \(reason)")
        }
    }

    let service: String
    /// `nil` for everything kept for the service, which can only be listed.
    let account: String?

    private var item: [CFString: Any] {
        var item: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
            kSecUseDataProtectionKeychain: true,
        ]
        item[kSecAttrAccount] = account
        return item
    }

    /// `nil` only for a secret that was never kept. One that can't be read now is an error.
    func read() throws -> Data? {
        var found: CFTypeRef?
        let status = SecItemCopyMatching(item.merging([kSecReturnData: true]) { $1 } as CFDictionary, &found)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let secret = found as? Data else { throw Failure(status: status) }
        return secret
    }

    /// Whose secrets are kept for the service.
    func accounts() throws -> [String] {
        var found: CFTypeRef?
        let wanted: [CFString: Any] = [kSecReturnAttributes: true, kSecMatchLimit: kSecMatchLimitAll]
        let status = SecItemCopyMatching(item.merging(wanted) { $1 } as CFDictionary, &found)
        if status == errSecItemNotFound { return [] }
        guard status == errSecSuccess, let items = found as? [[CFString: Any]] else { throw Failure(status: status) }
        return items.compactMap { $0[kSecAttrAccount] as? String }
    }

    func save(_ secret: Data) throws {
        let kept: [CFString: Any] = [
            kSecValueData: secret,
            kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        var status = SecItemAdd(item.merging(kept) { $1 } as CFDictionary, nil)
        if status == errSecDuplicateItem { status = SecItemUpdate(item as CFDictionary, kept as CFDictionary) }
        guard status == errSecSuccess else { throw Failure(status: status) }
    }

    func remove() throws {
        let status = SecItemDelete(item as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Failure(status: status) }
    }
}
