import SwiftUI

/// The usual times something can wait for, and any other on a page of its own. It stays open, and says why, when the
/// time picked is refused.
struct TimeSheet: View {
    let title: LocalizedStringKey
    let action: LocalizedStringKey
    let note: LocalizedStringKey?
    /// What is being done with the time picked, once that takes longer than a moment.
    let working: String?
    let choose: (Date) async throws -> Void
    @State private var times: [SnoozeTime] = []
    @State private var picksDate: Bool
    @State private var isChoosing = false
    @State private var refusal: String?
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        BottomSheet(title: title, detents: picksDate ? [.large] : [.medium, .large], isBusy: isChoosing) {
            if let refusal { FailureLine(words: refusal).padding(.vertical, 8) }
            if let working, isChoosing {
                HStack(spacing: 12) {
                    ProgressView()
                    Text(working)
                }
                .accessibilityElement(children: .combine)
                .padding(.vertical, 8)
            }
            if picksDate {
                SnoozeDate(action: action, choose: finish)
            } else {
                SnoozeTimes(times: times, choose: finish) { picksDate = true }
            }
            if let note { Text(note).font(.subheadline).foregroundStyle(Color.mute).padding(.top, 12) }
        }
        // Over glass the times are hard to read in the dark, where a page of an email behind it is white.
        .presentationBackground(Color.sheet)
        .onChange(of: picksDate) { AccessibilityNotification.ScreenChanged().post() }
        // Some may have passed while the app was away.
        .task(id: scenePhase) { times = await SnoozeTime.toCome() }
    }

    /// With `picksDate`, when the usual times were offered already.
    init(
        title: LocalizedStringKey, action: LocalizedStringKey, note: LocalizedStringKey? = nil, working: String? = nil, picksDate: Bool = false,
        choose: @escaping (Date) async throws -> Void
    ) {
        (self.title, self.action, self.note, self.working, self.choose) = (title, action, note, working, choose)
        _picksDate = State(initialValue: picksDate)
    }

    private func finish(_ time: Date) {
        guard !isChoosing else { return }
        isChoosing = true
        Task {
            do {
                try await choose(time)
                dismiss()
            } catch {
                refusal = error.words
                times = await SnoozeTime.toCome()
            }
            isChoosing = false
        }
    }
}

extension TimeSheet {
    static let sendLaterNote: LocalizedStringKey = "If Merle is closed then, it can go out later: when Merle is next opened at the latest."

    static func sendLater(picksDate: Bool = false, choose: @escaping (Date) async throws -> Void) -> TimeSheet {
        TimeSheet(
            title: "Send later", action: "Send later", note: sendLaterNote, picksDate: picksDate, choose: choose
        )
    }
}
