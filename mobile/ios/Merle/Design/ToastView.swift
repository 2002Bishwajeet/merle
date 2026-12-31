import SwiftUI

/// What just happened, with a way back where there is one. It floats over the mail, so it is glass.
private struct ToastView: View {
    let toast: Toast
    let undo: () -> Void

    var body: some View {
        // Counts down just after each full second before it leaves; anything else stays as it is.
        TimelineView(.periodic(from: (toast.leaves ?? .distantFuture).addingTimeInterval(-59.99), by: 1)) { time in
            HStack {
                if toast.isWorking { ProgressView().padding(.trailing, 4).accessibilityHidden(true) }
                // VoiceOver heard the time once, and isn't told every second.
                Text(toast.words(at: time.date)).monospacedDigit().accessibilityLabel(toast.text).font(.subheadline).padding(.vertical, 12)
                Spacer(minLength: 8)
                if toast.canUndo(at: time.date) {
                    Button("Undo", action: undo)
                        .font(.subheadline.bold())
                        .foregroundStyle(Color.cta)
                        .frame(minWidth: 44, minHeight: 48)
                        .contentShape(.rect)
                        .buttonStyle(.plain)
                }
            }
        }
        .foregroundStyle(Color.ink)
        .padding(.horizontal, 20)
        .frame(minHeight: 48)
        .glassEffect(.regular.interactive(), in: .rect(cornerRadius: 24))
    }
}

extension View {
    /// Shows `toast` above the bottom bar for six seconds, or that long after its message left, and reads it out.
    func toast(_ toast: Binding<Toast?>, undo: @escaping (Toast) -> Void) -> some View {
        modifier(ToastModifier(toast: toast, undo: undo))
    }
}

private struct ToastModifier: ViewModifier {
    @Binding var toast: Toast?
    let undo: (Toast) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottom) {
                if let shown = toast {
                    ToastView(toast: shown) { undo(shown) }
                        .padding(EdgeInsets(top: 0, leading: 16, bottom: 64, trailing: 16))
                        .transition(reduceMotion ? .opacity : .opacity.combined(with: .offset(y: 12)))
                        .id(shown.id)
                        .task {
                            AccessibilityNotification.Announcement(shown.words(at: .now)).post()
                            guard !shown.isWorking else { return }
                            try? await Task.sleep(for: .seconds(Toast.seconds + max(0, shown.leaves?.timeIntervalSinceNow ?? 0)))
                            if !Task.isCancelled, toast?.id == shown.id { toast = nil }
                        }
                }
            }
            .animation(.snappy(duration: 0.25), value: toast?.id)
    }
}
