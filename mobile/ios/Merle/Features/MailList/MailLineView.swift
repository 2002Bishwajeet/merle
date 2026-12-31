import SwiftUI

/// A line of the list: the heading of a day, or a conversation that opens, is selected by holding it, and is swiped to
/// do something with it.
struct MailLineView: View {
    let line: MailList.Line
    let list: MailList
    let open: (Chosen) -> Void
    private let swipes = Swipes()

    var body: some View {
        // One container a line: a bare `switch` has List build every line to count its rows.
        VStack(spacing: 0) {
            switch line.id {
            case .day(let day): DayHeading(title: day.dayHeading)
            case .thread(let chosen): conversation(chosen)
            }
        }
        .onAppear { list.onScreen.insert(line.id) }
        .onDisappear { list.onScreen.remove(line.id) }
        .swipeActions(edge: .leading) { swipe(swipes.leading) }
        .swipeActions(edge: .trailing) { swipe(swipes.trailing) }
    }

    private func conversation(_ chosen: Chosen) -> some View {
        let (row, isSelected) = (list.rows[chosen], list.selected.contains(chosen))
        return Button {
            if list.isSelecting { list.toggle(chosen) } else { open(chosen) }
        } label: {
            ThreadRow(thread: row, isSelected: isSelected)
        }
        .buttonStyle(RowButtonStyle(background: isSelected ? .selected : .clear))
        .highPriorityGesture(LongPressGesture().onEnded { _ in list.select(chosen) })
        .disabled(list.isSelecting && list.isActing)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
        .accessibilityActions {
            if !list.isSelecting {
                Button("Select") { list.select(chosen) }
                // VoiceOver has those of the swipes already.
                let places = list.folders(of: [chosen])
                ForEach(RowAction.allCases.filter { $0 != swipes.leading && $0 != swipes.trailing && list.can($0, in: places) }, id: \.self) { action in
                    Button(list.title(of: action, for: [chosen])) { list.perform(action, on: [chosen]) }
                }
            }
        }
        .padding(.horizontal, 4)
        .task(id: row == nil) { await list.show(line.position) }
    }

    @ViewBuilder private func swipe(_ action: RowAction) -> some View {
        if let chosen = line.id.thread, !list.isSelecting, list.can(action, in: list.folders(of: [chosen])) {
            Button(list.title(of: action, for: [chosen]), image: action.icon) { list.perform(action, on: [chosen]) }
                .tint(action == .delete ? .red : .swipe)
        }
    }
}
