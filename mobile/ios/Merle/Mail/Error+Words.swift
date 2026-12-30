import Foundation

extension Error {
    /// What went wrong, as a sentence to show.
    var words: String {
        switch self {
        case let error as MailError: error.message
        case let error as FormError: error.message
        default: localizedDescription
        }
    }
}

private extension MailError {
    var message: String {
        switch self {
        case .WrongKey(let words), .KeyLength(let words), .Store(let words), .Gone(let words), .KeyChanged(let words),
            .NoPassword(let words), .NeedsBrowser(let words), .SignInRefused(let words), .Offline(let words), .Unreachable(let words), .Untrusted(let words),
            .Server(let words), .TooLarge(let words), .NotHereYet(let words), .CannotSend(let words),
            .CannotEdit(let words), .BeingSent(let words), .FileUnreadable(let words), .FilesTooLarge(let words),
            .FileNotSaved(let words), .CannotDo(let words):
            words
        }
    }
}

private extension FormError {
    var message: String {
        switch self {
        case .Email(let words), .Password(let words), .ImapHost(let words), .ImapPort(let words), .SmtpHost(let words),
            .SmtpPort(let words):
            words
        }
    }
}
