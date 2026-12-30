import Foundation

extension OpenedMessage {
    /// How to leave its mailing list, but for a page that isn't safe to open.
    var leaving: UnsubscribeOffer? {
        if case .page(let address) = unsubscribe?.way, URL(string: address)?.scheme?.lowercased() != "https" { return nil }
        return unsubscribe
    }
}
