import SwiftUI

/// The Inbox's tabs, and what a swipe over a row does.
struct InboxSettingsView: View {
    let openTabs: () -> Void
    private let swipes = Swipes()

    var body: some View {
        CardPage(title: String(localized: "Inbox")) {
            Button(action: openTabs) { CardRow(title: "Inbox tabs") }.buttonStyle(.plain).padding(.top, 8)
            ChoiceRow(title: "Swipe right", choices: RowAction.allCases, name: \.title, choice: swipes.$leading)
            ChoiceRow(title: "Swipe left", choices: RowAction.allCases, name: \.title, choice: swipes.$trailing)
        }
    }
}
