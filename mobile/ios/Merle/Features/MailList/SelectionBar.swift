import SwiftUI

/// What to do with the selected conversations, under the thumb.
struct SelectionBar: View {
    static let actions = [RowAction.archive, .delete, .move, .snooze, .read]

    let list: MailList
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        let places = list.folders(of: list.selected)
        HStack(spacing: 0) {
            ForEach(Self.actions, id: \.self) { button($0, isOffered: list.can($0, in: places)) }
        }
        .foregroundStyle(Color.ink)
        .disabled(list.isActing)
        .padding(.horizontal, 8)
        .glassEffect(.regular.interactive(), in: .capsule)
        .padding(.horizontal, 16)
        .offeringTimes()
    }

    private func button(_ action: RowAction, isOffered: Bool) -> some View {
        Group {
            if action == .snooze {
                TimeMenu(choose: snooze) {
                    list.asked = Asked(action: .snooze, chosen: Array(list.selected), picksDate: true)
                } label: { mark(of: action) }
            } else {
                Button { list.perform(action, on: Array(list.selected)) } label: { mark(of: action) }
            }
        }
        .buttonStyle(.plain)
        .disabled(!isOffered)
        .accessibilityLabel(list.title(of: action, for: list.selected))
        .accessibilityShowsLargeContentViewer { Label(label(of: action), image: icon(of: action)) }
    }

    private func mark(of action: RowAction) -> some View {
        VStack(spacing: 4) {
            Image(icon(of: action))
            // Five words side by side stay whole up to here; larger ones show while a button is held.
            if !textSize.isAccessibilitySize { Text(label(of: action)).font(.caption2.weight(.medium)).lineLimit(1).minimumScaleFactor(0.7) }
        }
        .frame(maxWidth: .infinity, minHeight: 56)
        .contentShape(.rect)
    }

    private func snooze(until time: Date) {
        Task { await list.attempt { try await list.snooze(Array(list.selected), until: time) } }
    }

    private func label(of action: RowAction) -> String {
        guard action == .read else { return list.title(of: action, for: list.selected) }
        return list.hasUnread(list.selected) ? String(localized: "Read") : String(localized: "Unread")
    }

    private func icon(of action: RowAction) -> ImageResource { action == .read && !list.hasUnread(list.selected) ? .mail : action.icon }
}
