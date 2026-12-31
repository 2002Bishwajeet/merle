import Foundation

extension Mail {
    /// The store of this phone. A debug build started with `-samples 10000` has made-up mail in a store of its own,
    /// and with `-store name` it starts on an empty one of that name, for the UI tests.
    static func onThisPhone() async throws -> Mail {
        var place = URL.applicationSupportDirectory.appending(path: "Merle", directoryHint: .isDirectory)
        #if DEBUG
        let samples = UInt32(clamping: UserDefaults.standard.integer(forKey: "samples"))
        if let name = UserDefaults.standard.string(forKey: "store") {
            place = .temporaryDirectory.appending(path: name, directoryHint: .isDirectory)
        } else if samples > 0 {
            place = .cachesDirectory.appending(path: "samples", directoryHint: .isDirectory)
        }
        let passwords = place.lastPathComponent == "Merle" ? Passwords() : Passwords(service: "email.merle.test-password")
        let mail = try Mail(directory: place, key: StoreKey.load(), passwords: passwords)
        if samples > 0 { try await mail.addSamples(samples) }
        return mail
        #else
        return try Mail(directory: place, key: StoreKey.load(), passwords: Passwords())
        #endif
    }
}

extension UserDefaults {
    /// What the app remembers beside the mail, nothing of it secret. That of a debug build's `-store name` is its own.
    static var ofThisPhone: UserDefaults {
        #if DEBUG
        standard.string(forKey: "store").flatMap(UserDefaults.init(suiteName:)) ?? .standard
        #else
        .standard
        #endif
    }
}
