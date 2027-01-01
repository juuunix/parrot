// Picks the language of the UI. The code has the text in English, and each other language has a table like the one in Korean.swift.
import Foundation

/// Whether macOS, or this app in System Settings, is set to Korean. Everyone else gets English.
let inKorean: Bool = {
    #if !INSTALLED
    if let forced = ProcessInfo.processInfo.environment["YTS_LANG"] { return forced == "ko" }
    #endif
    return Bundle.preferredLocalizations(from: ["en", "ko"], forPreferences: Locale.preferredLanguages).first == "ko"
}()

/// Text in the user's language. `values` replace {0} and {1}. `place` separates texts that are the same in English but not in other languages.
func L(_ english: String, _ values: String..., in place: String? = nil) -> String {
    var out = inKorean ? korean[place.map { "\($0)/\(english)" } ?? english] ?? english : english
    if out.contains("{이/가}"), let first = values.first { out = out.replacingOccurrences(of: "{이/가}", with: Words.josa(first)) }
    for (n, value) in values.enumerated() { out = out.replacingOccurrences(of: "{\(n)}", with: value) }
    return out
}
