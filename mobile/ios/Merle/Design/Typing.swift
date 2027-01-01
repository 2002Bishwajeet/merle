import SwiftUI

/// The fields of the page being typed in. SwiftUI only knows the next one where a page names each of its own, and
/// these pages are made of parts that have theirs.
@MainActor enum Typing {
    /// The field typed in last: SwiftUI tells of return once it has taken the focus away.
    private static weak var last: UIView?

    /// Whether there is a field before and after `field`, which is now typed in.
    @discardableResult static func began(in field: UIView?) -> (hasPrevious: Bool, hasNext: Bool) {
        last = field
        return (self.field(-1) != nil, self.field(1) != nil)
    }

    /// Goes on to the field after, or before; past the last one the keyboard goes.
    static func move(by steps: Int) {
        if let field = field(steps) { field.becomeFirstResponder() } else { end() }
    }

    static func end() { UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil) }

    /// Scrolls the page to the cursor, with some air around it. The system does so itself, but before the field has
    /// grown by what was put in it. SwiftUI tells of the new size before the field has it, so this waits a turn.
    static func showCursor() {
        DispatchQueue.main.async {
            guard let field = last as? UITextView, field.isFirstResponder, let chosen = field.selectedTextRange, chosen.isEmpty, let page else { return }
            page.scrollRectToVisible(page.convert(field.caretRect(for: chosen.end).insetBy(dx: 0, dy: -8), from: field), animated: true)
        }
    }

    /// What scrolls the field typed in.
    private static var page: UIScrollView? {
        var view = last?.superview
        while let here = view, !(here is UIScrollView) { view = here.superview }
        return view as? UIScrollView
    }

    private static func field(_ steps: Int) -> UIView? {
        guard let last, let page else { return nil }
        let fields = inReadingOrder(fields(in: page))
        guard let place = fields.firstIndex(of: last), fields.indices.contains(place + steps) else { return nil }
        return fields[place + steps]
    }

    private static func fields(in view: UIView) -> [UIView] {
        if view is UITextField || view is UITextView { return view.canBecomeFirstResponder ? [view] : [] }
        return view.subviews.flatMap(fields)
    }

    /// Down the page, and along a line where two stand side by side.
    private static func inReadingOrder(_ fields: [UIView]) -> [UIView] {
        let placed = fields.map { ($0, $0.convert($0.bounds, to: nil)) }
        return placed.sorted { one, other in
            if one.1.maxY <= other.1.midY || other.1.maxY <= one.1.midY { return one.1.midY < other.1.midY }
            return (one.1.midX < other.1.midX) == (one.0.effectiveUserInterfaceLayoutDirection == .leftToRight)
        }
        .map(\.0)
    }
}

extension View {
    /// For a page with fields: return goes on to the next one, and above the keyboard are the ways to the one before
    /// and after and to put it away, which a keyboard of digits or a field of many lines has no key for.
    func fieldsInTurn() -> some View { modifier(FieldsInTurn()) }

    /// A tap beside what is on the page puts the keyboard away. Only there: on all of it, a tap on a button would do that and no more.
    func endsTypingBeside() -> some View { background { Color.clear.contentShape(.rect).onTapGesture(perform: Typing.end) } }

    /// For a page's last field: return does what the page is for.
    func submits(_ action: @escaping () -> Void) -> some View { submitLabel(.go).onSubmit(action).submitScope() }
}

private struct FieldsInTurn: ViewModifier {
    @State private var hasPrevious = false
    @State private var hasNext = false

    func body(content: Content) -> some View {
        content
            .submitLabel(.next)
            .onSubmit { Typing.move(by: 1) }
            .toolbar {
                ToolbarItemGroup(placement: .keyboard) {
                    Button { Typing.move(by: -1) } label: { Icon(.chevronDown).rotationEffect(.degrees(180)) }
                        .accessibilityLabel("Previous field")
                        .disabled(!hasPrevious)
                    Button { Typing.move(by: 1) } label: { Icon(.chevronDown) }
                        .accessibilityLabel("Next field")
                        .disabled(!hasNext)
                    Spacer()
                    Button("Done") { Typing.end() }
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: UITextField.textDidBeginEditingNotification)) { look(at: $0) }
            .onReceive(NotificationCenter.default.publisher(for: UITextView.textDidBeginEditingNotification)) { look(at: $0) }
    }

    private func look(at began: Notification) { (hasPrevious, hasNext) = Typing.began(in: began.object as? UIView) }
}
