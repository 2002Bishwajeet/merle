import SwiftUI

/// Lays views out in lines, as words are, and gives the last one, a text field, what is left of its line.
struct FlowLayout: Layout {
    private let spacing: CGFloat = 6
    /// The least the last view gets before it moves to a line of its own.
    private let leastRest: CGFloat = 96

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let frames = frames(in: proposal.width ?? .infinity, subviews)
        return CGSize(width: proposal.width ?? frames.map(\.maxX).max() ?? 0, height: frames.map(\.maxY).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (view, frame) in zip(subviews, frames(in: bounds.width, subviews)) {
            view.place(
                at: CGPoint(x: bounds.minX + frame.minX, y: bounds.minY + frame.minY), proposal: ProposedViewSize(frame.size)
            )
        }
    }

    private func frames(in width: CGFloat, _ subviews: Subviews) -> [CGRect] {
        var frames: [CGRect] = []
        var (x, y, height): (CGFloat, CGFloat, CGFloat) = (0, 0, 0)
        for (index, view) in subviews.enumerated() {
            let isLast = index == subviews.count - 1
            var size = view.sizeThatFits(ProposedViewSize(width: width, height: nil))
            if x > 0, x + (isLast ? leastRest : size.width) > width {
                (x, y, height) = (0, y + height, 0)
            }
            if isLast, width.isFinite { size.width = width - x }
            frames.append(CGRect(origin: CGPoint(x: x, y: y), size: size))
            x += size.width + spacing
            height = max(height, size.height)
        }
        return frames
    }
}
