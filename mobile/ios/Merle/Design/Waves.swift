import SwiftUI

/// The waves on a key's card, as in the desktop's key-waves.svg.
struct Waves: View {
    var body: some View {
        Canvas { context, size in
            for line in 0..<3 {
                var wave = Path()
                var x: CGFloat = line == 1 ? -27 : 0
                let y = 10 + CGFloat(line) * 16
                wave.move(to: CGPoint(x: x, y: y))
                var up = true
                while x < size.width {
                    let end = CGPoint(x: x + 27, y: y)
                    wave.addQuadCurve(to: end, control: CGPoint(x: x + 13.5, y: up ? y - 9 : y + 9))
                    x = end.x
                    up.toggle()
                }
                context.stroke(wave, with: .color(.cta), lineWidth: 1.25)
            }
        }
        .frame(height: 52)
        .opacity(0.5)
        .mask { LinearGradient(stops: [.init(color: .clear, location: 0), .init(color: .black, location: 0.7)], startPoint: .leading, endPoint: .trailing) }
        .accessibilityHidden(true)
    }
}
