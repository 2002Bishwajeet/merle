import SwiftUI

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
