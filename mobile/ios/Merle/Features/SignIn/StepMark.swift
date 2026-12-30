import SwiftUI

struct StepMark: View {
    private static let count = 3
    let step: Int

    var body: some View {
        HStack(spacing: 4) {
            ForEach(1...Self.count, id: \.self) { mark in
                Capsule().fill(mark <= step ? Color.cta : .line).frame(width: 24, height: 4)
            }
        }
        .frame(height: 44)
        .accessibilityElement()
        .accessibilityLabel("Step \(step) of \(Self.count)")
    }
}
