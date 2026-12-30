import SwiftUI

/// The sheet behind More, with the times to snooze until and the folders to move to on pages of their own.
struct MoreView: View {
    private enum Page { case actions, snooze, date, move }

    let reader: Reader
    let folders: [Folder]
    let choose: (MoreChoice) -> Void
    @State private var page = Page.actions
    @State private var times: [SnoozeTime] = []

    var body: some View {
        Group {
            switch page {
            case .actions:
                BottomSheet(title: "More", detents: [.fraction(0.66), .large]) {
                    MoreActions(reader: reader, choose: choose, snooze: { page = .snooze }, move: { page = .move })
                }
            case .snooze:
                BottomSheet(title: "Snooze until…") {
                    SnoozeTimes(times: times, choose: { choose(.snooze($0)) }, pickDate: { page = .date })
                }
            case .date:
                BottomSheet(title: "Snooze until…", detents: [.large]) {
                    SnoozeDate(action: "Snooze") { choose(.snooze($0)) }
                }
            case .move:
                BottomSheet(title: "Move to") {
                    ForEach(folders, id: \.id) { folder in
                        SheetRow(title: folder.title, icon: folder.icon) { choose(.move(folder)) }
                    }
                }
            }
        }
        // Over glass the times are hard to read in the dark, where a page of an email behind it is white.
        .presentationBackground(Color.sheet)
        .onChange(of: page) { AccessibilityNotification.ScreenChanged().post() }
        .task { times = await SnoozeTime.toCome() }
    }
}
