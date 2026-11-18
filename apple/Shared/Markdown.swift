// The answers' Markdown, as the apps show it (AGL-083, D14).

import Foundation

/// Basic Markdown: emphasis, code, links; the lines kept.
func markdown(_ text: String) -> AttributedString {
    let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
    return (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
}
