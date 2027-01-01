import Foundation
import Testing
import UIKit

@testable import Merle

@MainActor
struct SettingsTests {
    @Test func theNoticesOfOthersCodeAreShownRowByRow() throws {
        let made = LicenceNotice.all(in: """
            # Third-party notices

            Adapted code.

            | Our file | Source | Licence |
            |---|---|---|
            | `a.rs` | [Spool](https://example.org/spool) at 4d74a01: `b.rs` | MIT |
            """)
        #expect(made.count == 3 && made[0] == .heading("Third-party notices"))
        guard case .code(let source, let licence) = made[2] else {
            Issue.record("\(made)")
            return
        }
        #expect(String(source.characters) == "Spool at 4d74a01: b.rs" && String(licence.characters) == "MIT")
        #expect(source.runs.contains { $0.link != nil })

        let all = LicenceNotice.all(in: thirdPartyNotices())
        #expect(all.count { if case .code = $0 { true } else { false } } > 20 && !includedCode().isEmpty)
        #expect(!all.contains { if case .words(let words) = $0 { words.characters.contains("|") } else { false } })
    }

    @Test func aReportNamesTheModelAndNotThePhone() {
        #expect(UIDevice.modelNumber.contains(/^iPhone\d+,\d+$/))
    }
}
