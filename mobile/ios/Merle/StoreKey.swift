import Foundation
import Security

/// The key of the mail store, in the Keychain: it never leaves this phone, not even in a backup.
enum StoreKey {
    struct Failure: LocalizedError {
        let status: OSStatus

        var errorDescription: String? {
            let reason = SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)"
            return "Merle can't reach its key in the Keychain: \(reason)"
        }
    }

    private static var item: [CFString: Any] { [
        kSecClass: kSecClassGenericPassword,
        kSecAttrService: "email.merle.store-key",
        kSecAttrAccount: "default",
        kSecUseDataProtectionKeychain: true,
    ] }

    /// The key made on first use.
    static func load() throws -> Data {
        var found: CFTypeRef?
        let query = item.merging([kSecReturnData: true]) { $1 }
        let status = SecItemCopyMatching(query as CFDictionary, &found)
        if status == errSecSuccess, let key = found as? Data { return key }
        // Only a key that was never made is made now: a new one couldn't open a store that exists.
        guard status == errSecItemNotFound else { throw Failure(status: status) }
        return try make()
    }

    private static func make() throws -> Data {
        var key = Data(count: 32)
        let random = key.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, 32, $0.baseAddress!) }
        guard random == errSecSuccess else { throw Failure(status: random) }
        let new = item.merging([
            kSecValueData: key,
            kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]) { $1 }
        let status = SecItemAdd(new as CFDictionary, nil)
        guard status == errSecSuccess else { throw Failure(status: status) }
        return key
    }
}
