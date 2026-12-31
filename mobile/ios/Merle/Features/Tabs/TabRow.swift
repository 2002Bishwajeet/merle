import SwiftUI

/// A tab, what it takes and how much it has. All but Primary can be dragged and hidden.
struct TabRow: View {
    let tab: TabSettings
    let tabs: InboxTabs
    let open: () -> Void
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        HStack(spacing: 0) {
            Icon(.gripVertical, size: 18).foregroundStyle(Color.mute).opacity(tab.isPrimary ? 0 : 1).padding(.trailing, 10)
            layout {
                Button(action: open) {
                    AdaptiveStack(alignment: .center) {
                        VStack(alignment: .leading, spacing: 0) {
                            Text(tab.name)
                            Text(tab.takes).font(.subheadline).foregroundStyle(Color.mute)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        if !tab.hidden, tab.conversations > 0 {
                            Text(tab.conversations, format: .number).font(.subheadline.monospacedDigit()).foregroundStyle(Color.mute)
                        }
                    }
                    .frame(minHeight: 44)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(spoken)
                .accessibilityAddTraits(.isButton)
                .accessibilityActions {
                    if tabs.canMove(tab.id, by: -1) { Button("Move up") { move(by: -1) } }
                    if tabs.canMove(tab.id, by: 1) { Button("Move down") { move(by: 1) } }
                }
                HStack(spacing: 0) {
                    if !tab.isPrimary {
                        Button { Task { await tabs.hide(tab, !tab.hidden) } } label: {
                            Icon(tab.hidden ? .eyeOff : .eye, size: 20).foregroundStyle(Color.mute).frame(minWidth: 44, minHeight: 44).contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(tab.hidden ? "Show \(tab.name)" : "Hide \(tab.name)")
                    }
                    // It does what the name does, which VoiceOver has.
                    Button(action: open) { Icon(.chevronRight, size: 18).foregroundStyle(Color.mute).frame(minWidth: 24, minHeight: 44).contentShape(.rect) }
                        .buttonStyle(.plain)
                        .accessibilityHidden(true)
                }
            }
        }
    }

    /// The largest text has its buttons below it.
    private var layout: AnyLayout {
        textSize.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4)) : AnyLayout(HStackLayout(spacing: 0))
    }

    private var spoken: String {
        [
            tab.name, tab.takes,
            tab.hidden ? String(localized: "Hidden, its mail is in Primary") : String(localized: "\(tab.conversations) conversations"),
        ].joined(separator: ", ")
    }

    private func move(by steps: Int) {
        Task {
            if let words = await tabs.move(tab.id, by: steps) { AccessibilityNotification.Announcement(words).post() }
        }
    }
}
