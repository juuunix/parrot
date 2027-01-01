// The reading screen: a pinned header, and paragraphs with their times alongside. Used for finished transcripts and while transcribing.
import AppKit

private extension NSAttributedString.Key {
    /// Marks the time text. The value is the second at which the paragraph starts.
    static let timeAt = NSAttributedString.Key("parrot.time")
}

/// The paragraphs. Clicking a time opens that moment of the video, and copying selected text includes the times.
@MainActor
final class ScriptText: NSTextView {
    private(set) var paras: [Para] = []
    /// For each paragraph, its whole range and where its text starts.
    private var spans: [(whole: NSRange, text: Int)] = []
    private var column: CGFloat = 58
    /// Only text set all at once is laid out in steps. Paragraphs appended during transcription are fully laid out as they arrive.
    private var lazy = false
    var videoId: String?
    var words = ""
    var onTime: ((Double) -> Void)?
    private var hoverRange: NSRange?
    private enum Effect { case word, time }
    /// Words now fading in, and the time of a new paragraph.
    private var effects: [(range: NSRange, start: CFTimeInterval, kind: Effect)] = []
    private var link: Ticker?
    private var area: NSTrackingArea?

    init() {
        let storage = NSTextStorage(), manager = NSLayoutManager(), container = NSTextContainer(size: NSSize(width: 100, height: CGFloat.greatestFiniteMagnitude))
        manager.usesFontLeading = false
        container.lineFragmentPadding = 0
        container.widthTracksTextView = true
        manager.addTextContainer(container); storage.addLayoutManager(manager)
        super.init(frame: .zero, textContainer: container)
        isEditable = false; isSelectable = true; drawsBackground = false; isRichText = true
        textContainerInset = .zero
        isVerticallyResizable = false; isHorizontallyResizable = false
        isAutomaticLinkDetectionEnabled = false
        selectedTextAttributes = [.backgroundColor: NSColor.selectedTextBackgroundColor]
        setAccessibilityLabel(L("Transcript"))
    }
    required init?(coder: NSCoder) { fatalError() }

    override var isFlipped: Bool { true }
    override var mouseDownCanMoveWindow: Bool { false }

    private var made: (column: CGFloat, time: [NSAttributedString.Key: Any], body: [NSAttributedString.Key: Any])?
    /// Attributes for times and text. Every paragraph must share the same ones, or layout gets slow.
    private func styles() -> (time: [NSAttributedString.Key: Any], body: [NSAttributedString.Key: Any]) {
        if let made, made.column == column { return (made.time, made.body) }
        let p = NSMutableParagraphStyle()
        p.minimumLineHeight = TextStyle.body.line; p.maximumLineHeight = TextStyle.body.line
        p.tabStops = [NSTextTab(textAlignment: .left, location: column)]; p.defaultTabInterval = column
        p.headIndent = column; p.firstLineHeadIndent = 0; p.paragraphSpacing = 13
        p.lineBreakStrategy = [.hangulWordPriority, .pushOut]
        let bf = TextStyle.body.font, tf = TextStyle.time.font
        let bodyUp = (TextStyle.body.line - (bf.ascender - bf.descender)) / 2
        // The time is centered in its own line height. Convert that to an offset from the body baseline.
        let timeUp = (TextStyle.body.line + bf.descender) - ((TextStyle.time.line - (tf.ascender - tf.descender)) / 2 + tf.ascender)
        made = (column, [.font: tf, .paragraphStyle: p, .baselineOffset: timeUp], [.font: bf, .paragraphStyle: p, .baselineOffset: bodyUp])
        return (made!.time, made!.body)
    }

    /// Times are blue when they can be clicked.
    private var timeColor: NSColor { videoId == nil ? Color.muted : Color.accentPress }

    /// The text of one paragraph, and where its body starts within it.
    private func piece(_ para: Para, last: Bool) -> (NSAttributedString, Int) {
        let (ts, bs) = styles()
        let quiet = para.text == L("(no speech)")
        let clock = Words.clock(para.at)
        let out = NSMutableAttributedString(string: clock, attributes: ts.merging([.foregroundColor: timeColor, .timeAt: para.at]) { $1 })
        out.append(NSAttributedString(string: "\t", attributes: bs))
        let start = out.length
        // Line breaks made by the user stay inside the same paragraph.
        let text = para.text.precomposedStringWithCanonicalMapping.replacingOccurrences(of: "\n", with: "\u{2028}")
        let body = NSMutableAttributedString(string: text, attributes: bs.merging([.foregroundColor: quiet ? Color.muted : Color.text]) { $1 })
        if !words.isEmpty { Marking.mark(body, words: words) }
        out.append(body)
        if !last { out.append(NSAttributedString(string: "\n", attributes: bs)) }
        return (out, start)
    }

    /// Replaces all paragraphs.
    func set(_ new: [Para]) {
        effects = []; stop()
        measured = nil; partial = false; lazy = true
        paras = new
        // Videos over an hour have longer times, so widen the column.
        let longest = new.map(\.at).max().map { Words.clock($0) } ?? ""
        column = max(58, ceil((longest as NSString).size(withAttributes: [.font: TextStyle.time.font]).width) + 10)
        let all = NSMutableAttributedString()
        spans = []
        for (i, p) in new.enumerated() {
            let (s, start) = piece(p, last: i == new.count - 1)
            spans.append((NSRange(location: all.length, length: s.length), all.length + start))
            all.append(s)
        }
        textStorage?.setAttributedString(all)
    }

    /// Removes paragraphs from the end until `count` are left.
    func keep(_ count: Int) {
        guard count < paras.count, let storage = textStorage else { return }
        measured = nil
        let from = count == 0 ? 0 : spans[count - 1].whole.upperBound - (count == paras.count ? 0 : 1)
        storage.deleteCharacters(in: NSRange(location: from, length: storage.length - from))
        paras.removeSubrange(count...); spans.removeSubrange(count...)
        if count > 0 { spans[count - 1].whole.length = from - spans[count - 1].whole.location }
        effects.removeAll { $0.range.upperBound > from }
    }

    func append(_ para: Para) {
        guard let storage = textStorage else { return }
        measured = nil; lazy = false
        if !paras.isEmpty { storage.append(NSAttributedString(string: "\n", attributes: styles().body)); spans[spans.count - 1].whole.length += 1 }
        let (s, start) = piece(para, last: true)
        let at = storage.length
        spans.append((NSRange(location: at, length: s.length), at + start))
        storage.append(s)
        paras.append(para)
    }

    /// Reveals the last paragraph word by word. `before` is the part already visible, so only the added words animate.
    /// Returns how many seconds it takes to finish.
    func reveal(before: String, rush: Double, fresh: Bool) -> Double {
        guard let last = spans.last, let storage = textStorage else { return 0 }
        let text = (storage.string as NSString).substring(from: last.text) as NSString
        let skip = (before.precomposedStringWithCanonicalMapping as NSString).length
        // A word includes the spaces before it.
        var words: [NSRange] = [], at = 0
        while at < text.length {
            var end = at
            while end < text.length, isSpace(text.character(at: end)) { end += 1 }
            if end == text.length { break }
            while end < text.length, !isSpace(text.character(at: end)) { end += 1 }
            words.append(NSRange(location: at, length: end - at)); at = end
        }
        let news = words.filter { $0.upperBound > skip }
        guard !news.isEmpty else { return 0 }
        let gap = min(0.038, 1.5 / Double(news.count)) / rush, now = CACurrentMediaTime()
        for (n, w) in news.enumerated() { effects.append((NSRange(location: last.text + w.location, length: w.length), now + Double(n) * gap, .word)) }
        if fresh { effects.append((NSRange(location: last.whole.location, length: last.text - 1 - last.whole.location), now, .time)) }
        run()
        return Double(news.count) * gap
    }

    private func isSpace(_ c: unichar) -> Bool { c == 0x20 || c == 0x2028 || c == 0x0a || c == 0x09 || c == 0xa0 || c == 0x3000 }

    private func run() {
        guard link == nil, window != nil else { tick(); return }
        link = Ticker(self) { [weak self] _ in self?.tick() }
        tick()
    }
    private func stop() { link?.stop(); link = nil }

    /// New text appears in blue and turns black. Only the color is overlaid, so the layout does not move.
    private func tick() {
        guard let manager = layoutManager else { return }
        let now = CACurrentMediaTime()
        func out(_ x: Double) -> Double { 1 - (1 - x) * (1 - x) }
        var left: [(range: NSRange, start: CFTimeInterval, kind: Effect)] = []
        for e in effects {
            let p = (now - e.start) / (e.kind == .word ? 0.7 : 0.5)
            if p >= 1 || window == nil { manager.removeTemporaryAttribute(.foregroundColor, forCharacterRange: e.range); continue }
            let base = e.kind == .word ? Color.text : timeColor
            let color: NSColor
            if e.kind == .time { color = base.withAlphaComponent(out(max(0, p))) }
            else if p < 0 { color = Color.accent.withAlphaComponent(0) }
            else if p < 0.4 { color = Color.accent.withAlphaComponent(out(p / 0.4)) }
            else { color = Color.accent.blended(withFraction: out((p - 0.4) / 0.6), of: base) ?? base }
            manager.addTemporaryAttribute(.foregroundColor, value: color, forCharacterRange: e.range)
            left.append(e)
        }
        effects = left
        if effects.isEmpty { stop() }
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil { stop(); return }
        if !effects.isEmpty { run() }
        if partial { more() }
    }

    /// The measured height, reused until the text or width changes. For long text it is an estimate until layout finishes.
    private var measured: (width: CGFloat, height: CGFloat)?

    // ── Long text: lay out the beginning and show it at once, then do the rest in small steps so the UI does not freeze ──
    // Laying out a 5-hour video (667 paragraphs) in one go freezes the UI for about 0.4 seconds. If the user looks at or clicks
    // a part that is not laid out yet, macOS lays out up to there right away, so positions are always correct.
    /// Characters laid out per step. Only text more than twice this long is split.
    private static let step = 10_000
    /// Whether step-by-step layout is in progress.
    private(set) var partial = false
    /// Called when layout is complete and the height is final.
    var onSettled: (() -> Void)?

    private func more() {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.004) { [weak self] in
            guard let self, self.partial, self.window != nil, let manager = self.layoutManager, let storage = self.textStorage else { return }
            let from = manager.firstUnlaidCharacterIndex()
            if from < storage.length { manager.ensureLayout(forCharacterRange: NSRange(location: from, length: min(ScriptText.step, storage.length - from))) }
            if manager.firstUnlaidCharacterIndex() < storage.length { self.more() } else { self.settle(); self.onSettled?() }
        }
    }
    /// Lays out everything that is left. Use it when the exact total height is needed.
    func settle() {
        guard partial, let manager = layoutManager, let container = textContainer else { return }
        partial = false; measured = nil
        manager.ensureLayout(for: container)
        needsDisplay = true
    }
    /// Estimates the height from `from` to `to` by counting characters.
    private func guess(from: Int, to: Int, width: CGFloat) -> CGFloat {
        guard let storage = textStorage else { return 0 }
        let all = storage.string as NSString, font: [NSAttributedString.Key: Any] = [.font: TextStyle.body.font]
        let wide = ("가나다라마바사아자차" as NSString).size(withAttributes: font).width / 10
        let narrow = ("the quick brown fox jumps over " as NSString).size(withAttributes: font).width / 31
        var h: CGFloat = 0
        for s in spans where s.whole.upperBound > from && s.whole.location < to {
            var w: CGFloat = 0
            for i in max(s.text, from)..<max(s.text, from, min(to, s.whole.upperBound)) { w += all.character(at: i) < 0x1100 ? narrow : wide }
            h += max(1, (w / max(1, width - column)).rounded(.up)) * TextStyle.body.line + 13
        }
        return h
    }
    // macOS immediately lays out everything up to the area asked to redraw. Adding the view to a window asks for the whole text,
    // so until layout is complete, pass on only the visible part.
    override func setNeedsDisplay(_ rect: NSRect, avoidAdditionalLayout flag: Bool) {
        guard lazy, let manager = layoutManager, let length = textStorage?.length, length > ScriptText.step * 2, manager.firstUnlaidCharacterIndex() < length else { super.setNeedsDisplay(rect, avoidAdditionalLayout: flag); return }
        let seen = window == nil ? .zero : rect.intersection(visibleRect)
        if !seen.isEmpty { super.setNeedsDisplay(seen, avoidAdditionalLayout: true) }
    }

    /// The height at this width.
    func height(width: CGFloat) -> CGFloat {
        guard let manager = layoutManager, let container = textContainer, !paras.isEmpty else { return 0 }
        if let measured, measured.width == width { return measured.height }
        if frame.width != width { setFrameSize(NSSize(width: width, height: frame.height)) }
        if container.size.width != width { container.size = NSSize(width: width, height: .greatestFiniteMagnitude) }
        let length = textStorage?.length ?? 0
        if lazy, length > ScriptText.step * 2, manager.firstUnlaidCharacterIndex() < length {
            manager.ensureLayout(forCharacterRange: NSRange(location: 0, length: ScriptText.step))
            let from = manager.firstUnlaidCharacterIndex()
            if from < length {
                let done = manager.lineFragmentRect(forGlyphAt: manager.glyphIndexForCharacter(at: max(0, from - 1)), effectiveRange: nil).maxY
                // Scale the estimate for the rest by how the real height of the laid-out part compares with its estimate.
                let h = ceil(done + guess(from: from, to: length, width: width) * done / max(1, guess(from: 0, to: from, width: width))) + 13
                measured = (width, h)
                if !partial { partial = true; more() }
                return h
            }
        }
        partial = false
        manager.ensureLayout(for: container)
        let h = ceil(manager.usedRect(for: container).height) + 13
        measured = (width, h)
        return h
    }

    /// The top and height of a paragraph.
    func rect(of index: Int) -> NSRect? {
        guard spans.indices.contains(index), let manager = layoutManager, let container = textContainer else { return nil }
        return manager.boundingRect(forGlyphRange: manager.glyphRange(forCharacterRange: spans[index].whole, actualCharacterRange: nil), in: container)
    }

    /// The paragraph at `y` below the top.
    func index(at y: CGFloat) -> Int? { paras.indices.first { (rect(of: $0)?.maxY ?? 0) > y } }

    private func time(at point: NSPoint) -> (Double, NSRange)? {
        guard let manager = layoutManager, let container = textContainer, let storage = textStorage, storage.length > 0 else { return nil }
        var fraction: CGFloat = 0
        let glyph = manager.glyphIndex(for: point, in: container, fractionOfDistanceThroughGlyph: &fraction)
        guard manager.boundingRect(forGlyphRange: NSRange(location: glyph, length: 1), in: container).contains(point) else { return nil }
        var range = NSRange()
        guard let at = storage.attribute(.timeAt, at: manager.characterIndexForGlyph(at: glyph), effectiveRange: &range) as? Double else { return nil }
        return (at, range)
    }

    /// Like other buttons, times respond to the first click even when the window was in the background.
    override func acceptsFirstMouse(for e: NSEvent?) -> Bool { videoId != nil && e.flatMap { time(at: convert($0.locationInWindow, from: nil)) } != nil }
    override func mouseDown(with e: NSEvent) {
        if videoId != nil, let (at, _) = time(at: convert(e.locationInWindow, from: nil)) { onTime?(at); return }
        super.mouseDown(with: e)
    }

    // The cursor is an arrow everywhere. Hovering over a time underlines it.
    override func resetCursorRects() { addCursorRect(bounds, cursor: .arrow) }
    override func cursorUpdate(with e: NSEvent) { NSCursor.arrow.set() }
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let area { removeTrackingArea(area) }
        area = NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self)
        addTrackingArea(area!)
    }
    override func mouseMoved(with e: NSEvent) {
        NSCursor.arrow.set()
        let found = videoId == nil ? nil : time(at: convert(e.locationInWindow, from: nil))?.1
        if found == hoverRange { return }
        if let old = hoverRange { layoutManager?.removeTemporaryAttribute(.underlineStyle, forCharacterRange: old) }
        if let found { layoutManager?.addTemporaryAttribute(.underlineStyle, value: NSUnderlineStyle.single.rawValue, forCharacterRange: found) }
        hoverRange = found
        toolTip = found == nil ? nil : L("Open this moment in YouTube")
    }
    override func mouseExited(with e: NSEvent) {
        guard let old = hoverRange else { return }
        layoutManager?.removeTemporaryAttribute(.underlineStyle, forCharacterRange: old)
        hoverRange = nil
    }

    /// The selected text, with the time in front of each paragraph.
    func chosen() -> String? {
        let sel = selectedRange()
        guard sel.length > 0, let storage = textStorage else { return nil }
        var parts: [String] = []
        for (i, s) in spans.enumerated() {
            let textRange = NSRange(location: s.text, length: s.whole.upperBound - s.text)
            let cut = NSIntersectionRange(textRange, sel)
            guard cut.length > 0 else { continue }
            let text = (storage.string as NSString).substring(with: cut).replacingOccurrences(of: "\u{2028}", with: "\n").trimmingCharacters(in: .newlines)
            if !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { parts.append("[\(Words.clock(paras[i].at))] \(text)") }
        }
        return parts.isEmpty ? nil : parts.joined(separator: "\n\n")
    }

    override func copy(_ sender: Any?) {
        guard let text = chosen() else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    // Right-clicking selected text offers only Copy. Without a selection there is no menu, to leave out the system items that do not belong here.
    override func menu(for e: NSEvent) -> NSMenu? {
        guard selectedRange().length > 0 else { return nil }
        let m = NSMenu()
        m.addItem(withTitle: L("Copy"), action: #selector(copy(_:)), keyEquivalent: "").target = self
        return m
    }
    override func validateUserInterfaceItem(_ item: NSValidatedUserInterfaceItem) -> Bool {
        if item.action == #selector(copy(_:)) { return selectedRange().length > 0 }
        if item.action == #selector(selectAll(_:)) { return true }
        return false
    }
}

/// The reading screen. The header (title, buttons, video details, progress bar) stays in place while the text scrolls.
@MainActor
final class ReadBody: Box, Body {
    let centered = false
    let head = Box(background: Color.paper)
    var pinned: NSView? { head }
    let title = Label()
    let meta = Label()
    var bar: Bar?
    var tools: [IconButton] = []
    let text = ScriptText()
    /// Shimmering lines where the next text will appear. Only there while transcribing.
    var next: [Shimmer] = []
    var note: NoteView?
    private var titleString = "", words = ""
    /// Left and right padding inside the header. When the sidebar is folded, the header moves to the center together with the text.
    var inset: CGFloat = MainView.pad { didSet { head.needsLayout = true } }
    private(set) var editor: NSTextField?

    init(title: String, words: String = "") {
        super.init(frame: .zero)
        titleString = title; self.words = words
        head.add(self.title, meta)
        add(text)
        setTitle(title)
        head.onLayout = { [weak self] _ in self?.layoutHead() }
    }
    required init?(coder: NSCoder) { fatalError() }

    func setTitle(_ t: String) {
        titleString = t
        let s = NSMutableAttributedString(attributedString: TextStyle.title.string(t.precomposedStringWithCanonicalMapping, color: Color.text))
        if !words.isEmpty { Marking.mark(s, words: words) }
        title.text = s
        head.needsLayout = true
    }
    func setMeta(_ s: String) { meta.text = TextStyle.meta.string(s, color: Color.muted); head.needsLayout = true }
    func build() {
        tools.forEach { head.addSubview($0); $0.image.color = Color.onControl }
        if let bar { head.addSubview(bar) }
        if let note { addSubview(note) }
        next.forEach(addSubview)
    }

    private var toolsWidth: CGFloat { CGFloat(tools.count) * 32 }
    private func titleWidth(_ width: CGFloat) -> CGFloat { width - toolsWidth + 7 - 16 }
    private func headHeight(width: CGFloat) -> CGFloat {
        max(title.size(width: titleWidth(width)).height, 30) + 2 + max(19.5, meta.size(width: width).height) + (bar == nil ? 0 : 13)
    }
    /// Distance from the top of this view to the header. A notice, if any, sits above it.
    var pinnedHome: CGFloat { note.map { $0.height(width: bounds.width) + 16 } ?? 0 }

    func height(width: CGFloat) -> CGFloat {
        let n = note.map { $0.height(width: width) + 16 } ?? 0
        let t = text.height(width: width)
        return n + headHeight(width: width) + 24 + t + (next.isEmpty ? 0 : 36)
    }

    override func layout() {
        super.layout()
        let w = bounds.width
        var y: CGFloat = 0
        if let note { let h = note.height(width: w); note.frame = NSRect(x: 0, y: 0, width: w, height: h); y = h + 16 }
        let hh = headHeight(width: w)
        head.setFrameSize(NSSize(width: head.frame.width, height: hh))
        y += hh + 24
        let th = text.height(width: w)
        text.frame = NSRect(x: 0, y: y, width: w, height: th)
        y += th
        if next.count == 2 {
            // The space below the last paragraph also serves as the space above the first line.
            next[0].frame = NSRect(x: 58, y: y, width: w - 58, height: 11)
            next[1].frame = NSRect(x: 58, y: y + 18, width: (w - 58) * 0.62, height: 11)
        }
    }

    private func layoutHead() {
        let w = head.bounds.width - inset * 2, tw = titleWidth(w)
        let th = title.size(width: tw).height
        title.frame = NSRect(x: inset, y: 0, width: tw, height: th)
        editor?.frame = title.frame.insetBy(dx: -4, dy: 0)
        // Align the right edge of the icons with the right edge of the text.
        var x = inset + w + 7 - toolsWidth
        for t in tools { t.frame = NSRect(x: x, y: -1, width: 32, height: 32); x += 32 }
        let top = max(th, 30) + 2
        let mh = max(19.5, meta.size(width: w).height)
        meta.frame = NSRect(x: inset, y: top, width: w, height: mh)
        bar?.frame = NSRect(x: inset, y: top + mh + 8, width: w, height: 5)
    }

    // ── Rename in place. Enter or a click elsewhere saves, Esc cancels ──
    func rename(done: @escaping (String?) -> Void) {
        guard editor == nil else { return }
        let f = RenameField(string: titleString)
        f.font = TextStyle.title.font; f.textColor = Color.text
        f.isBordered = false; f.focusRingType = .none
        f.drawsBackground = true; f.backgroundColor = Color.selected
        f.cell?.wraps = true; f.cell?.isScrollable = false
        f.setAccessibilityLabel(L("Name"))
        // macOS does not end editing when the click lands on something that cannot take focus, such as a button or empty space.
        // So end it ourselves on any click outside the field.
        let outside = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak f] e in
            if let f, f.window === e.window, !f.bounds.contains(f.convert(e.locationInWindow, from: nil)) { f.end(true) }
            return e
        }
        f.finish = { [weak self, weak f] save in
            if let outside { NSEvent.removeMonitor(outside) }
            guard let self, let f, self.editor === f else { return }
            // Include characters still being composed by the input method.
            let name = (f.currentEditor()?.string ?? f.stringValue).split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
            self.editor = nil
            f.removeFromSuperview()
            self.title.isHidden = false
            done(save && !name.isEmpty && name != self.titleString ? name : nil)
        }
        editor = f
        title.isHidden = true
        head.addSubview(f)
        head.needsLayout = true
        head.layoutSubtreeIfNeeded()
        window?.makeFirstResponder(f)
        f.currentEditor()?.selectAll(nil)
    }
}

final class RenameField: NSTextField, NSTextFieldDelegate {
    var finish: ((Bool) -> Void)?
    private var ended = false
    convenience init(string: String) { self.init(frame: .zero); stringValue = string; delegate = self; isEditable = true }
    func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
        if sel == #selector(NSResponder.insertNewline(_:)) { end(true); return true }
        if sel == #selector(NSResponder.cancelOperation(_:)) { end(false); return true }
        return false
    }
    func controlTextDidEndEditing(_ n: Notification) { end(true) }
    func end(_ save: Bool) { if !ended { ended = true; finish?(save) } }
}
