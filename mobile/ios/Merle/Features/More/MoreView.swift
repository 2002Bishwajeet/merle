import SwiftUI

/// The sheet behind More, with the times to snooze until and the folders to move to on pages of their own.
struct MoreView: View {
    private enum Page { case actions, snooze, move }

    let reader: Reader
    let folders: [Folder]
    let snooze: (Date) async throws -> Void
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
                    try await snooze($0)
                    choose(.snoozed)
                }
            case .move:
                BottomSheet(title: "Move to") {
                    ForEach(folders, id: \.id) { folder in
                        SheetRow(title: folder.title, icon: folder.icon) { choose(.move(folder)) }
                    }
                }
            }
        }
        .presentationBackground(Color.sheet)
        .onChange(of: page) { AccessibilityNotification.ScreenChanged().post() }
    }
}
