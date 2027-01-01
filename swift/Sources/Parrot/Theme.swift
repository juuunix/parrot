// Design values: colors, type and icons.
import AppKit

extension NSColor {
    convenience init(hex: UInt32, alpha: CGFloat = 1) {
        self.init(srgbRed: CGFloat((hex >> 16) & 0xff) / 255, green: CGFloat((hex >> 8) & 0xff) / 255, blue: CGFloat(hex & 0xff) / 255, alpha: alpha)
    }
}

enum Color {
    static let side = NSColor(hex: 0xf2f4f6)
    static let paper = NSColor.white
    static let field = NSColor.white
    static let selected = NSColor(hex: 0xe8f3ff)
    static let hover = NSColor(hex: 0xe9ecef)
    static let accent = NSColor(hex: 0x3182f6)
    static let accentPress = NSColor(hex: 0x1b64da)
    static let text = NSColor(hex: 0x191f28)
    static let muted = NSColor(hex: 0x6b7684)
    /// Gray text in the sidebar. One step darker because its background is gray.
    static let sideMuted = NSColor(hex: 0x4e5968)
    static let line = NSColor(hex: 0xd9dee4)
    static let track = NSColor(hex: 0xdfe4ea)
    static let onControl = NSColor(hex: 0x4e5968)
    static let beak = NSColor(hex: 0xf5b014)
    static let mark = NSColor(hex: 0xfff0b3)
    static let error = NSColor(hex: 0xd22030)
    /// Red text on glass. Darker so that it stays readable when something dark is behind the window.
    static let glassError = NSColor(hex: 0xa81422)
    static let errorSoft = NSColor(hex: 0xffeeee)
    /// Placeholders while loading.
    static let skeleton = NSColor(hex: 0x191f28, alpha: 0.11)
}

enum Radius { static let s: CGFloat = 6, m: CGFloat = 8, l: CGFloat = 12 }
enum Metric { static let sideWidth: CGFloat = 300, railWidth: CGFloat = 60 }

/// A text style. `line` is the line height in points. Text is centered vertically in its line.
struct TextStyle {
    let weight: CGFloat, size: CGFloat, line: CGFloat
    var tracking: CGFloat = 0
    var tabular = false

    static let title = TextStyle(weight: 700, size: 21, line: 21 * 1.4)
    static let app = TextStyle(weight: 700, size: 17, line: 17 * 1.4)
    static let section = TextStyle(weight: 600, size: 12, line: 12 * 1.4)
    static let item = TextStyle(weight: 600, size: 13, line: 13 * 1.4)
    static let body = TextStyle(weight: 400, size: 15, line: 15 * 1.65)
    static let time = TextStyle(weight: 500, size: 13, line: 13 * 1.9, tabular: true)
    static let meta = TextStyle(weight: 400, size: 13, line: 13 * 1.5)
    /// `meta` for numbers that count up, so that nothing moves
    static let count = TextStyle(weight: 400, size: 13, line: 13 * 1.5, tabular: true)
    static let small = TextStyle(weight: 400, size: 12, line: 12 * 1.45)
    static let control = TextStyle(weight: 500, size: 13, line: 13 * 1.3)
    static let button = TextStyle(weight: 600, size: 13, line: 13)
    static let setting = TextStyle(weight: 600, size: 14, line: 14 * 1.4)
    static let mono = TextStyle(weight: -1, size: 12, line: 18)

    var font: NSFont { Fonts.font(weight: weight, size: size, tabular: tabular) }

    /// Attributes for the text. Sets the line height and keeps lines from breaking inside a Korean word.
    func attributes(color: NSColor, align: NSTextAlignment = .left, lineBreak: NSLineBreakMode = .byWordWrapping) -> [NSAttributedString.Key: Any] {
        let font = self.font
        let p = NSMutableParagraphStyle()
        p.minimumLineHeight = line; p.maximumLineHeight = line
        p.alignment = align; p.lineBreakMode = lineBreak
        p.lineBreakStrategy = [.hangulWordPriority, .pushOut]
        // A larger line height leaves the text at the bottom. Raise it by half of the extra height to center it.
        let natural = font.ascender - font.descender + font.leading
        var a: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: color, .paragraphStyle: p, .baselineOffset: (line - natural) / 2]
        if tracking != 0 { a[.kern] = tracking }
        return a
    }

    func string(_ text: String, color: NSColor, align: NSTextAlignment = .left, lineBreak: NSLineBreakMode = .byWordWrapping) -> NSAttributedString {
        NSAttributedString(string: text, attributes: attributes(color: color, align: align, lineBreak: lineBreak))
    }
}

enum Fonts {
    private static var base: CTFontDescriptor?
    private static var cache: [String: NSFont] = [:]

    /// Loads the Pretendard font bundled with the app. Falls back to the system font.
    static func load(_ url: URL) {
        guard let data = try? Data(contentsOf: url), let all = CTFontManagerCreateFontDescriptorsFromData(data as CFData) as? [CTFontDescriptor] else { return }
        base = all.first
    }

    static func font(weight: CGFloat, size: CGFloat, tabular: Bool = false) -> NSFont {
        if weight < 0 { return NSFont.monospacedSystemFont(ofSize: size, weight: .regular) }
        let key = "\(weight)-\(size)-\(tabular)"
        if let f = cache[key] { return f }
        var font: NSFont
        if let base {
            // The 'wght' axis.
            var d = CTFontDescriptorCreateCopyWithVariation(base, 2003265652 as CFNumber, weight)
            if tabular {
                let feature: [CFString: Any] = [kCTFontFeatureTypeIdentifierKey: kNumberSpacingType, kCTFontFeatureSelectorIdentifierKey: kMonospacedNumbersSelector]
                d = CTFontDescriptorCreateCopyWithAttributes(d, [kCTFontFeatureSettingsAttribute: [feature]] as CFDictionary)
            }
            font = CTFontCreateWithFontDescriptor(d, size, nil) as NSFont
        } else {
            let w: NSFont.Weight = weight >= 800 ? .heavy : weight >= 700 ? .bold : weight >= 600 ? .semibold : weight >= 500 ? .medium : .regular
            font = tabular ? NSFont.monospacedDigitSystemFont(ofSize: size, weight: w) : NSFont.systemFont(ofSize: size, weight: w)
        }
        cache[key] = font
        return font
    }
}

// ── Icons ──
enum Icon: String {
    case down = "M5 7l4 4l4-4"
    case link = "M7.5 10.5a3 3 0 0 0 4.2 0l3-3a3 3 0 0 0-4.2-4.2l-1 1M10.5 7.5a3 3 0 0 0-4.2 0l-3 3a3 3 0 0 0 4.2 4.2l1-1"
    case find = "M13 8a5 5 0 1 1-10 0a5 5 0 0 1 10 0M12 12l4 4"
    case side = "M4.6 3.4h8.8a2 2 0 0 1 2 2v7.2a2 2 0 0 1-2 2H4.6a2 2 0 0 1-2-2V5.4a2 2 0 0 1 2-2zM7.2 3.4v11.2"
    case gear = "M7.59 3.48L7.86 1.49L10.14 1.49L10.41 3.48L11.91 4.10L13.51 2.88L15.12 4.49L13.90 6.09L14.52 7.59L16.51 7.86L16.51 10.14L14.52 10.41L13.90 11.91L15.12 13.51L13.51 15.12L11.91 13.90L10.41 14.52L10.14 16.51L7.86 16.51L7.59 14.52L6.09 13.90L4.49 15.12L2.88 13.51L4.10 11.91L3.48 10.41L1.49 10.14L1.49 7.86L3.48 7.59L4.10 6.09L2.88 4.49L4.49 2.88L6.09 4.10ZM11.4 9a2.4 2.4 0 1 1-4.8 0a2.4 2.4 0 0 1 4.8 0"
    case copy = "M8.4 6.3h4.3a2.1 2.1 0 0 1 2.1 2.1v4.3a2.1 2.1 0 0 1-2.1 2.1H8.4a2.1 2.1 0 0 1-2.1-2.1V8.4a2.1 2.1 0 0 1 2.1-2.1zM11.7 6.3v-1a2.1 2.1 0 0 0-2.1-2.1H5.3a2.1 2.1 0 0 0-2.1 2.1v4.3a2.1 2.1 0 0 0 2.1 2.1h1"
    case youtube = "M5.2 4.2h7.6a2.7 2.7 0 0 1 2.7 2.7v4.2a2.7 2.7 0 0 1-2.7 2.7H5.2a2.7 2.7 0 0 1-2.7-2.7V6.9a2.7 2.7 0 0 1 2.7-2.7zM7.7 7l3.4 2-3.4 2z"
    case check = "M3.8 9.4l3.5 3.5 6.9-7.4"
    case more = "M3.5 9a.5 .5 0 1 0 1 0a.5 .5 0 1 0-1 0M8.5 9a.5 .5 0 1 0 1 0a.5 .5 0 1 0-1 0M13.5 9a.5 .5 0 1 0 1 0a.5 .5 0 1 0-1 0"
    case stop = "M5 5l8 8M13 5l-8 8"

    /// The path in an 18×18 box. The origin is at the top.
    var path: CGPath { SVGPath.parse(rawValue) }
}

/// Parses an SVG path string. Knows only the commands the icons use (M L H V A Z and lowercase).
enum SVGPath {
    static func parse(_ d: String) -> CGPath {
        let path = CGMutablePath()
        var numbers: [CGFloat] = []
        var command: Character = " "
        var now = CGPoint.zero, start = CGPoint.zero
        let chars = Array(d)
        var i = 0
        func flush() {
            var n = numbers[...]
            func take(_ k: Int) -> [CGFloat]? { guard n.count >= k else { return nil }; let v = Array(n.prefix(k)); n = n.dropFirst(k); return v }
            var cmd = command
            while true {
                let rel = cmd.isLowercase
                switch cmd.lowercased() {
                case "m":
                    guard let v = take(2) else { numbers = []; return }
                    now = rel ? CGPoint(x: now.x + v[0], y: now.y + v[1]) : CGPoint(x: v[0], y: v[1])
                    path.move(to: now); start = now
                    cmd = rel ? "l" : "L"
                case "l":
                    guard let v = take(2) else { numbers = []; return }
                    now = rel ? CGPoint(x: now.x + v[0], y: now.y + v[1]) : CGPoint(x: v[0], y: v[1])
                    path.addLine(to: now)
                case "h":
                    guard let v = take(1) else { numbers = []; return }
                    now.x = rel ? now.x + v[0] : v[0]; path.addLine(to: now)
                case "v":
                    guard let v = take(1) else { numbers = []; return }
                    now.y = rel ? now.y + v[0] : v[0]; path.addLine(to: now)
                case "a":
                    guard let v = take(7) else { numbers = []; return }
                    let end = rel ? CGPoint(x: now.x + v[5], y: now.y + v[6]) : CGPoint(x: v[5], y: v[6])
                    arc(path, from: now, to: end, rx: v[0], ry: v[1], rotation: v[2], large: v[3] != 0, sweep: v[4] != 0)
                    now = end
                default: numbers = []; return
                }
            }
        }
        while i < chars.count {
            let c = chars[i]
            if c.isLetter {
                flush()
                if c == "z" || c == "Z" { path.closeSubpath(); now = start; command = " " } else { command = c }
                i += 1
            } else if c == " " || c == "," {
                i += 1
            } else {
                // One number. "-" or "." may start the next number.
                var j = i, dot = false
                if chars[j] == "-" { j += 1 }
                while j < chars.count, chars[j].isNumber || (chars[j] == "." && !dot) { if chars[j] == "." { dot = true }; j += 1 }
                numbers.append(CGFloat(Double(String(chars[i..<j])) ?? 0))
                i = max(j, i + 1)
            }
        }
        flush()
        return path
    }

    /// Adds an SVG elliptical arc as curves.
    private static func arc(_ path: CGMutablePath, from p0: CGPoint, to p1: CGPoint, rx: CGFloat, ry: CGFloat, rotation: CGFloat, large: Bool, sweep: Bool) {
        var rx = abs(rx), ry = abs(ry)
        guard rx > 0, ry > 0, p0 != p1 else { path.addLine(to: p1); return }
        let phi = rotation * .pi / 180, cosp = cos(phi), sinp = sin(phi)
        let dx = (p0.x - p1.x) / 2, dy = (p0.y - p1.y) / 2
        let x1 = cosp * dx + sinp * dy, y1 = -sinp * dx + cosp * dy
        let lambda = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry)
        if lambda > 1 { rx *= sqrt(lambda); ry *= sqrt(lambda) }
        let num = max(0, rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1)
        let den = rx * rx * y1 * y1 + ry * ry * x1 * x1
        let k = (large == sweep ? -1 : 1) * sqrt(num / den)
        let cx1 = k * rx * y1 / ry, cy1 = -k * ry * x1 / rx
        let cx = cosp * cx1 - sinp * cy1 + (p0.x + p1.x) / 2, cy = sinp * cx1 + cosp * cy1 + (p0.y + p1.y) / 2
        func angle(_ ux: CGFloat, _ uy: CGFloat, _ vx: CGFloat, _ vy: CGFloat) -> CGFloat {
            let dot = ux * vx + uy * vy, len = sqrt(ux * ux + uy * uy) * sqrt(vx * vx + vy * vy)
            var a = acos(min(1, max(-1, dot / len)))
            if ux * vy - uy * vx < 0 { a = -a }
            return a
        }
        let t1 = angle(1, 0, (x1 - cx1) / rx, (y1 - cy1) / ry)
        var dt = angle((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry)
        if !sweep && dt > 0 { dt -= 2 * .pi } else if sweep && dt < 0 { dt += 2 * .pi }
        let parts = Int(ceil(abs(dt) / (.pi / 2)))
        let step = dt / CGFloat(parts), t = 4 / 3 * tan(step / 4)
        var a = t1
        for _ in 0..<parts {
            let b = a + step
            func point(_ ang: CGFloat) -> CGPoint { CGPoint(x: cx + rx * cos(ang) * cosp - ry * sin(ang) * sinp, y: cy + rx * cos(ang) * sinp + ry * sin(ang) * cosp) }
            func tangent(_ ang: CGFloat) -> CGPoint { CGPoint(x: -rx * sin(ang) * cosp - ry * cos(ang) * sinp, y: -rx * sin(ang) * sinp + ry * cos(ang) * cosp) }
            let s = point(a), e = point(b), ts = tangent(a), te = tangent(b)
            path.addCurve(to: e, control1: CGPoint(x: s.x + t * ts.x, y: s.y + t * ts.y), control2: CGPoint(x: e.x - t * te.x, y: e.y - t * te.y))
            a = b
        }
    }
}

// ── Turning values into text ──
enum Words {
    static func clock(_ seconds: Double) -> String {
        let s = Int(max(0, seconds).rounded(.down))
        func p(_ n: Int) -> String { n < 10 ? "0\(n)" : "\(n)" }
        return s >= 3600 ? "\(s / 3600):\(p(s / 60 % 60)):\(p(s % 60))" : "\(p(s / 60)):\(p(s % 60))"
    }

    static func length(_ seconds: Double) -> String {
        if seconds <= 0 { return "" }
        if seconds < 60 { return L("{0} sec", "\(Int(seconds.rounded()))") }
        let m = Int((seconds / 60).rounded())
        return m < 60 ? L("{0} min", "\(m)") : m % 60 == 0 ? L("{0} hr", "\(m / 60)") : L("{0} hr {1} min", "\(m / 60)", "\(m % 60)")
    }

    private static let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
    static func day(_ d: String) -> String {
        let ok = d.count == 10 && d.enumerated().allSatisfy { i, c in (i == 4 || i == 7) ? c == "-" : c.isASCII && c.isNumber }
        guard ok else { return "" }
        if inKorean { return d.replacingOccurrences(of: "-", with: ".") }
        let p = d.split(separator: "-").compactMap { Int($0) }
        return (1...12).contains(p[1]) ? "\(months[p[1] - 1]) \(p[2]), \(p[0])" : ""
    }

    static func dots(_ parts: String?...) -> String { parts.compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ") }

    static func url(_ id: String, at: Double? = nil) -> String { "https://www.youtube.com/watch?v=\(id)" + (at.map { "&t=\(Int($0.rounded(.down)))s" } ?? "") }

    /// "34 MB" or "1.1 GB". For a part, `of` is the whole, and both are in the same unit.
    static func bytes(_ n: Double, of whole: Double? = nil) -> String {
        if (whole ?? n) >= 1e9 { return L("{0} GB", String(format: "%.1f", n / 1e9)) }
        return L("{0} MB", "\(Int((n / 1e6).rounded(whole == nil ? .up : .down)))")
    }
    static func bytes(_ part: Double, slash whole: Double) -> String { "\(bytes(part >= whole ? whole : part, of: part >= whole ? nil : whole)) / \(bytes(whole))" }

    /// "English" for "en", in the language of the UI.
    static func language(_ code: String) -> String { Locale(identifier: inKorean ? "ko" : "en").localizedString(forLanguageCode: code) ?? code }

    /// Picks the Korean subject particle by whether the word ends in a consonant. If it does not end in Korean, both forms are shown.
    static func josa(_ word: String) -> String {
        guard let last = word.precomposedStringWithCanonicalMapping.unicodeScalars.last else { return "이(가)" }
        let n = Int(last.value) - 0xAC00
        return n >= 0 && n < 11172 ? (n % 28 > 0 ? "이" : "가") : "이(가)"
    }
}
