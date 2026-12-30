import Foundation

extension Error {
    /// What went wrong, as a sentence to show.
    var words: String {
        switch self as? MailError {
        case .WrongKey(let words), .KeyLength(let words), .Store(let words), .Gone(let words), .KeyChanged(let words),
            .SignInRefused(let words), .Unreachable(let words), .Untrusted(let words), .Server(let words), .TooLarge(let words):
            words
        case nil: localizedDescription
        }
    }
}
