import SwiftUI

/// One of Merle's icons (mobile/icons.py), which grows with the text beside it. It says nothing to VoiceOver:
/// the control it is in does.
struct Icon: View {
    private let name: String
    @ScaledMetric private var size: CGFloat

    init(_ name: String, size: CGFloat = 22) {
        self.name = name
        _size = ScaledMetric(wrappedValue: size, relativeTo: .body)
    }

    var body: some View {
        Image(decorative: name).resizable().frame(width: size, height: size)
    }
}

/// An icon that is a button of its own, 44 points or more each way.
struct IconButton: View {
    let icon: String
    let label: LocalizedStringKey
    var color = Color.ink
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Icon(icon).foregroundStyle(color).frame(minWidth: 44, minHeight: 44).contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

struct Avatar: View {
    let person: Person
    @ScaledMetric private var size: CGFloat

    init(_ person: Person, size: CGFloat = 40) {
        self.person = person
        _size = ScaledMetric(wrappedValue: size, relativeTo: .body)
    }

    var body: some View {
        let colors = Color.avatars[Int(person.tint) % Color.avatars.count]
        Text(person.initial)
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(colors.ink)
            .frame(width: size, height: size)
            .background(colors.paper, in: .circle)
            .accessibilityHidden(true)
    }
}

/// The action a screen is for, in the accent. A screen has one at most.
struct MainButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .multilineTextAlignment(.center)
            .foregroundStyle(Color.ctaInk)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: 48)
            .background(Color.cta, in: .rect(cornerRadius: 12))
            .opacity(configuration.isPressed ? 0.85 : 1)
    }
}

/// Every other button that needs an edge.
struct OutlineButtonStyle: ButtonStyle {
    var radius: CGFloat = 12
    var minHeight: CGFloat = 48

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(Color.ink)
            .padding(.horizontal, 14)
            .frame(minHeight: minHeight)
            .background(configuration.isPressed ? Color.active : Color.sheet, in: .rect(cornerRadius: radius))
            .overlay { RoundedRectangle(cornerRadius: radius).strokeBorder(Color.line) }
            .contentShape(.rect)
    }
}

/// A row that answers a press with its background.
struct RowButtonStyle: ButtonStyle {
    var background = Color.clear

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? Color.active : background, in: .rect(cornerRadius: 12))
            .contentShape(.rect)
    }
}

/// A bottom sheet as tall as what is in it, and no taller than the screen.
struct BottomSheet<Content: View>: View {
    let title: LocalizedStringKey
    @ViewBuilder let content: Content
    @State private var height: CGFloat = 320
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Text(title).font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                    Spacer(minLength: 8)
                    IconButton(icon: "close", label: "Close") { dismiss() }.padding(.trailing, -11)
                }
                .padding(.bottom, 12)
                content
            }
            .padding(EdgeInsets(top: 20, leading: 24, bottom: 16, trailing: 24))
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .foregroundStyle(Color.ink)
        .presentationDetents([.height(height)])
        .presentationDragIndicator(.visible)
        .presentationCornerRadius(28)
        .presentationBackground(Color.sheet)
    }
}

/// What just happened, with a way back where there is one. It floats, so it has a shadow.
struct ToastView: View {
    let toast: Toast
    let undo: () -> Void

    var body: some View {
        HStack {
            Text(toast.text).font(.subheadline).padding(.vertical, 8)
            Spacer(minLength: 8)
            if toast.change != nil {
                Button("Undo", action: undo)
                    .font(.subheadline.weight(.semibold))
                    .frame(minWidth: 44, minHeight: 48)
                    .contentShape(.rect)
                    .buttonStyle(.plain)
            }
        }
        .foregroundStyle(Color.ink)
        .padding(.leading, 16)
        .padding(.trailing, 8)
        .frame(minHeight: 48)
        .background(Color.raised, in: .rect(cornerRadius: 12))
        .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Color.line) }
        .shadow(color: .black.opacity(0.14), radius: 12, y: 8)
    }
}

/// One of Meryon's etchings (crates/app/assets/quiet), printed in the accent: the file is a mask, bright where
/// the ink is.
struct Etching: View {
    let name: String

    var body: some View {
        if let mask = UIImage(named: "\(name).webp") {
            Color.cta
                .aspectRatio(mask.size, contentMode: .fit)
                .mask { Image(uiImage: mask).resizable().luminanceToAlpha() }
                .accessibilityHidden(true)
        }
    }
}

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
