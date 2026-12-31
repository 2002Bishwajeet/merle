import SwiftUI

/// The sheet behind More, with the times to snooze until and the places to move to on pages of their own.
struct MoreView: View {
    private enum Page { case actions, snooze, move }

    let reader: Reader
    let list: MailList
    let choose: (MoreChoice) -> Void
    @State private var page = Page.actions

    var body: some View {
        Group {
            switch page {
            case .actions:
                BottomSheet(title: "More", detents: [.fraction(0.66), .large]) {
                    MoreActions(reader: reader, choose: choose, snooze: { page = .snooze }, move: { page = .move })
                }
            case .snooze:
                TimeSheet(title: "Snooze until…", action: "Snooze") {
                    try await list.snooze([reader.chosen], until: $0)
                    choose(.snoozed)
                }
            case .move:
                MoveView(list: list, chosen: [reader.chosen]) { choose(.move($0)) }
            }
        }
        .presentationBackground(Color.sheet)
        .onChange(of: page) { AccessibilityNotification.ScreenChanged().post() }
    }
}
