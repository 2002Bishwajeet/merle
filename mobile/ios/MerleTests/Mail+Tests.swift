import Foundation

@testable import Merle

extension Mail {
    /// An empty store of its own, whose passwords are no other test's.
    static func forTests(key: Data = Data(repeating: 0x11, count: 32), name: String = UUID().uuidString) throws -> Mail {
        return try Mail(
            directory: .temporaryDirectory.appending(path: name, directoryHint: .isDirectory),
            key: key,
            passwords: passwords(of: name)
        )
    }

    static func passwords(of name: String) -> Passwords { Passwords(service: "email.merle.tests.\(name)") }
}
