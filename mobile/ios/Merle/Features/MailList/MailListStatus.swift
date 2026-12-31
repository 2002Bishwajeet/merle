import SwiftUI

/// The line under the list's title. Apart from the list, which would be laid out anew with each message a sync brings.
struct MailListStatus: ViewModifier {
    let list: MailList
    let session: Session
    @Environment(\.dynamicTypeSize) private var textSize

    func body(content: Content) -> some View {
        content.navigationSubtitle(progress ?? (textSize.isAccessibilitySize ? list.status : list.statusOfWhose))
    }

    private var progress: String? { list.shown.lazy.compactMap { session.link(of: $0.id).progress }.first }
}
