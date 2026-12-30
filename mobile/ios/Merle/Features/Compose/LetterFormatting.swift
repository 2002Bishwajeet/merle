import SwiftUI

/// What the text of a message can look like, also when it is pasted: bold, italic and links, in Merle's own type.
struct LetterFormatting: AttributedTextFormattingDefinition {
    struct Scope: AttributeScope {
        let font: AttributeScopes.SwiftUIAttributes.FontAttribute
        let foregroundColor: AttributeScopes.SwiftUIAttributes.ForegroundColorAttribute
        let underlineStyle: AttributeScopes.SwiftUIAttributes.UnderlineStyleAttribute
        let link: AttributeScopes.FoundationAttributes.LinkAttribute
    }

    var body: some AttributedTextFormattingDefinition<Scope> {
        OwnFont()
        LinkColor()
        LinkLine()
    }

    private struct OwnFont: AttributedTextValueConstraint {
        typealias Scope = LetterFormatting.Scope
        typealias AttributeKey = AttributeScopes.SwiftUIAttributes.FontAttribute

        func constrain(_ container: inout Attributes) { container.font = container.font.look.font }
    }

    private struct LinkColor: AttributedTextValueConstraint {
        typealias Scope = LetterFormatting.Scope
        typealias AttributeKey = AttributeScopes.SwiftUIAttributes.ForegroundColorAttribute

        func constrain(_ container: inout Attributes) { container.foregroundColor = container.link == nil ? nil : .cta }
    }

    private struct LinkLine: AttributedTextValueConstraint {
        typealias Scope = LetterFormatting.Scope
        typealias AttributeKey = AttributeScopes.SwiftUIAttributes.UnderlineStyleAttribute

        func constrain(_ container: inout Attributes) { container.underlineStyle = container.link == nil ? nil : .single }
    }
}
