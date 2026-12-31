import Foundation
import SwiftUI
import Testing

@testable import Merle

@MainActor
struct LooksTests {
    private func session(_ mail: Mail, _ theme: Theme) async -> Session {
        let session = Session(kept: .ofNobody()) { mail }
        session.theme = theme
        await session.load()
        return session
    }

    @Test func aChosenLookShowsAtOnceAndFromTheFirstFrameOfTheNextStart() async throws {
        let (kept, mail) = (UserDefaults.ofNobody(), try await Mail.withSamples(5))
        let theme = Theme(kept: kept)
        #expect(theme.looks == Looks(appearance: .system, accent: .blue, density: .comfortable) && theme.scheme == nil)
        let session = await session(mail, theme)

        let chosen = Looks(appearance: .dusk, accent: .orange, density: .compact)
        let choosing = Task { await session.choose(chosen) }
        await Task.yield()
        try await until { theme.looks == chosen }
        #expect(theme.scheme == .dark)
        await choosing.value

        #expect(Theme(kept: kept).looks == chosen, "before the store is open")
        let another = Theme(kept: .ofNobody())
        _ = await self.session(mail, another)
        #expect(another.looks == chosen, "the store has it")
    }

    @Test func whatTheStoreHasCountsMoreThanTheCopy() async throws {
        let kept = UserDefaults.ofNobody()
        Theme(kept: kept).show(Looks(appearance: .dark, accent: .green, density: .compact))
        let theme = Theme(kept: kept)
        #expect(theme.looks.appearance == .dark)
        _ = await session(try await Mail.withSamples(5), theme)
        #expect(theme.looks.appearance == .system && Theme(kept: kept).looks == theme.looks)
    }

    @Test func aCopyThatIsNotUnderstoodIsLikeNone() {
        #expect(Looks(kept: ["appearance": "sepia", "accent": "green"]) == Looks(appearance: .system, accent: .green, density: .comfortable))
    }

    @Test func everyAccentCanBeReadOnEveryLook() {
        for accent in Accent.allCases {
            for (name, palette) in [("light", Palette.light(accent)), ("dark", .dark(accent)), ("dusk", .dark(accent, isDusk: true))] {
                #expect(contrast(palette.ctaInk, palette.cta) >= 4.5, "a button, \(accent) \(name)")
                for (place, paper) in [("sheet", palette.sheet), ("frame", palette.frame)] {
                    #expect(contrast(palette.cta, paper) >= 4.5, "words on the \(place), \(accent) \(name)")
                }
                #expect(contrast(0xFFFFFF, Palette.light(accent).cta) >= 4.5, "the white icon of a swipe, \(accent)")
                #expect(contrast(palette.ink, palette.sheet) >= 4.5 && contrast(palette.mute, palette.field) >= 4.5, "\(name)")
            }
        }
    }

    @Test func anAccentChangesNothingButItself() {
        var green = Palette.dark(.green, isDusk: true)
        #expect(green.cta == 0x4ADE80)
        green.cta = Palette.dusk.cta
        #expect(green.frame == Palette.dusk.frame && green.selected == Palette.dusk.selected && green.ctaInk == Palette.dusk.ctaInk && green.cta == 0x8DB8E8)
        #expect(Palette.light(.orange).cta == 0xC2410C && Palette.light(.blue).cta == Palette.light.cta)
    }

    private func contrast(_ one: UInt32, _ other: UInt32) -> Double {
        let light = [one, other].map { color in
            zip([16, 8, 0], [0.2126, 0.7152, 0.0722]).reduce(0.0) { sum, channel in
                let value = Double(color >> channel.0 & 0xFF) / 255
                return sum + channel.1 * (value <= 0.03928 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4))
            }
        }
        return (light.max()! + 0.05) / (light.min()! + 0.05)
    }
}
