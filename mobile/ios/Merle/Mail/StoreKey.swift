import Foundation
import Security

/// The key of the mail store.
enum StoreKey {
    static let kept = KeychainItem(service: "email.merle.store-key", account: "default")

    /// The key made on first use. Only one that was never made is made now: a new one couldn't open a store that
    /// exists.
    static func load(from item: KeychainItem = kept) throws -> Data {
        if let key = try item.read() { return key }
        var key = Data(count: 32)
        let random = key.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, 32, $0.baseAddress!) }
        guard random == errSecSuccess else { throw KeychainItem.Failure(status: random) }
        try item.save(key)
        return key
    }
}
