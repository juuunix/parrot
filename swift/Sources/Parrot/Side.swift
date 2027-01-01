// The sidebar: app name and settings, link field, search field, and the list of active jobs and the library.
import AppKit

/// One row of the list.
enum Row {
    case section(String)
    case job(Job, on: Bool, status: String)
    case check(Check, on: Bool, status: String)
    case library(ScriptInfo, on: Bool)
    case found(ScriptInfo, on: Bool, words: String)
    /// Shown when a search finds nothing.
    case hint(String)
    /// Placeholder while the list loads for the first time.
    case loading(Int)

    var id: String {
        switch self {
        case .section(let t): return "s:" + t
        case .job(let j, _, _): return "j:" + j.videoId
        case .check(let c, _, _): return "c:" + c.url
        case .library(let s, _), .found(let s, _, _): return "l:" + s.key
        case .hint: return "h"
        case .loading(let n): return "w:\(n)"
        }
    }

    /// If this is unchanged, the existing row view is reused. Job progress is left out because it is updated in place.
    var look: String {
        func all(_ parts: Any...) -> String { ([id] + parts.map { "\($0)" }).joined(separator: "\u{1f}") }
        switch self {
        case .section, .loading: return id
        case .hint(let t): return all(t)
        case .job(let j, let on, _): return all(on, j.title, j.state == "waiting")
        case .check(_, let on, let status): return all(on, status)
        case .library(let s, let on): return all(on, s.title, s.channel, s.seconds, s.videoId ?? "")
        case .found(let s, let on, let words): return all("찾음", on, s.title, s.channel, s.seconds, words, s.count, s.hits.first.map { "\($0)" } ?? "")
        }
    }
}

@MainActor
final class SideView: Box {
    let link = Field(icon: .link, placeholder: L("Paste a YouTube link"), label: L("YouTube link"))
    let find = Field(icon: .find, placeholder: L("Search transcripts"), label: L("Search"))
    let list = ListView()
    let gear = IconButton(.gear, label: L("Settings"))
    private let name = Label()
    private let hint = Label()
    private let tint = Box(background: Color.side)
    /// Whether macOS glass is behind the sidebar. If so, cover it with 70% light gray so that text stays readable over dark windows.
    var glass = false { didSet { tint.background = glass ? Color.side.withAlphaComponent(0.7) : Color.side; list.errorColor = errorColor } }
    private var errorColor: NSColor { glass ? Color.glassError : Color.error }
    /// When folded, the contents disappear and the background turns white.
    var folded = false { didSet { refold() } }
    private let content = Box()
    var contentAlpha: CGFloat { content.alphaValue }
    var contentHidden: Bool { content.isHidden }

    init() {
        super.init(frame: .zero)
        add(tint, content)
        name.text = SideView.logo(size: 20)
        name.setAccessibilityLabel("Parrot")
        content.add(name, gear, link, hint, find, list)
        hint.isHidden = true
        hint.setAccessibilityRole(.staticText)
    }
    required init?(coder: NSCoder) { fatalError() }

    /// "Parrot." with the period in the beak color.
    static func logo(size: CGFloat, text: String = "Parrot") -> NSAttributedString {
        let style = TextStyle(weight: 800, size: size, line: size * 1.2, tracking: -0.045 * size)
        let s = NSMutableAttributedString(attributedString: style.string(text, color: Color.text))
        s.append(style.string(".", color: Color.beak))
        return s
    }

    /// The notice right below the link field.
    func say(_ text: String, bad: Bool = false) {
        hint.text = TextStyle.small.string(text, color: bad ? errorColor : Color.sideMuted)
        hint.isHidden = text.isEmpty
        link.bad = bad
        needsLayout = true
    }

    private func refold() {
        // A folded sidebar must not be reachable by click, Tab or VoiceOver. When unfolding, unhide it first and then fade it in.
        if !folded { content.isHidden = false }
        let yes = folded
        content.fade(to: yes ? 0 : 1, over: 0.15)
        tint.fade(to: yes ? 0 : 1, over: 0.15)
        // Hide it about when the fade ends. Do not wait for the animation's completion, which may never come if the window is covered.
        guard yes else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + (Motion.still || Ticker.offscreen ? 0 : 0.16)) { [weak self] in
            if let self, self.folded { self.content.isHidden = true }
        }
        if let w = window, let first = w.firstResponder as? NSView, first.isDescendant(of: content) { w.makeFirstResponder(nil) }
    }

    override func hitTest(_ p: NSPoint) -> NSView? { folded ? nil : super.hitTest(p) }

    /// Where the fold button goes, next to settings. The caller converts it to window coordinates.
    var foldSlot: NSPoint { NSPoint(x: bounds.width - 16 + 7 - 32, y: 40) }

    override func layout() {
        super.layout()
        tint.frame = bounds
        // Keep the content width while folding so that the text does not rewrap.
        content.frame = NSRect(x: 0, y: 0, width: Metric.sideWidth, height: bounds.height)
        let w = Metric.sideWidth - 32
        var y: CGFloat = 40
        let n = name.size()
        name.frame = NSRect(x: 16, y: y + (32 - n.height) / 2, width: n.width + 2, height: n.height)
        // Settings and fold buttons. Align the right edge of the icons with the right edge of the fields below.
        gear.frame = NSRect(x: 16 + w + 7 - 64, y: y, width: 32, height: 32)
        y += 32 + 12
        link.frame = NSRect(x: 16, y: y, width: w, height: 37); y += 37 + 8
        if !hint.isHidden { let h = hint.size(width: w).height; hint.frame = NSRect(x: 16, y: y, width: w, height: h); y += h + 8 }
        find.frame = NSRect(x: 16, y: y, width: w, height: 37); y += 37 + 8
        list.frame = NSRect(x: 0, y: y, width: Metric.sideWidth, height: max(0, bounds.height - y))
    }
}

/// The list of active jobs and the library. Only visible rows are created, so a very large library stays light.
@MainActor
final class ListView: NSScrollView {
    private let doc = Box()
    private var rows: [Row] = [], frames: [NSRect] = []
    private var live: [Int: NSView] = [:]
    private let empty = Label()
    var errorColor = Color.error
    var onOpen: ((Row) -> Void)?
    /// Moves a waiting video in front of `before`, or to the end if `before` is nil.
    var onMove: ((String, String?) -> Void)?
    var onNudge: ((String, Int) -> Void)?
    var onRedraw: (() -> Void)?
    /// The list is not redrawn during a drag.
    private(set) var dragging = false
    /// The user has just dropped a video, which is already where it belongs.
    private var quietUntil: CFTimeInterval = 0

    init() {
        super.init(frame: .zero)
        drawsBackground = false
        plain()
        documentView = doc
        contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(scrolled), name: NSView.boundsDidChangeNotification, object: contentView)
        doc.addSubview(empty)
        empty.isHidden = true
    }
    required init?(coder: NSCoder) { fatalError() }

    /// Message in the middle of the list area when the library is empty.
    var emptyText = "" { didSet { empty.text = TextStyle.meta.string(emptyText, color: Color.sideMuted, align: .center); empty.isHidden = emptyText.isEmpty; needsLayout = true } }

    func set(_ new: [Row]) {
        // Keep the keyboard focus on the same row after redrawing.
        let focused = (window?.firstResponder as? ItemRow)?.row.id
        let at = contentView.bounds.origin
        // Keep the rows that did not change. If all were recreated, the row being pressed would vanish and the click would be lost.
        var kept: [String: [NSView]] = [:]
        let old = before(new)
        for (i, v) in live { kept[rows[i].look, default: []].append(v) }
        rows = new
        live = [:]
        place()
        for (i, row) in rows.enumerated() {
            guard !kept.isEmpty else { break }
            guard let v = kept[row.look]?.popLast() else { continue }
            if kept[row.look]?.isEmpty == true { kept[row.look] = nil }
            v.frame = frames[i]; live[i] = v
            if let item = v as? ItemRow { bind(item, row) }
        }
        kept.values.joined().forEach { $0.removeFromSuperview() }
        contentView.scroll(to: NSPoint(x: 0, y: min(at.y, max(0, doc.frame.height - contentView.bounds.height))))
        reflectScrolledClipView(contentView)
        fill()
        glide(from: old)
        if let focused, let i = rows.firstIndex(where: { $0.id == focused }), let v = view(at: i), window?.firstResponder !== v { window?.makeFirstResponder(v) }
    }

    /// Where each video is now, if videos are about to trade places or move to the library. Otherwise empty, and nothing slides.
    private func before(_ new: [Row]) -> [String: CGFloat] {
        func jobs(_ r: [Row]) -> [String] { r.compactMap { if case .job(let j, _, _) = $0 { return j.videoId }; return nil } }
        let (was, now) = (jobs(rows), jobs(new)), library = Set(new.compactMap { if case .library(let s, _) = $0 { return s.key }; return nil })
        let traded = was.filter(now.contains) != now.filter(was.contains), finished = was.contains { !now.contains($0) && library.contains($0) }
        guard traded || finished, !Motion.still, CACurrentMediaTime() > quietUntil else { return [:] }
        var out: [String: CGFloat] = [:]
        for i in live.keys { out[String(rows[i].id.dropFirst(rows[i].id.hasPrefix("s:") ? 0 : 2))] = frames[i].minY }
        return out
    }
    private func glide(from old: [String: CGFloat]) {
        for (i, v) in live {
            guard let y = old[String(rows[i].id.dropFirst(rows[i].id.hasPrefix("s:") ? 0 : 2))], abs(y - frames[i].minY) > 0.5 else { continue }
            v.wantsLayer = true
            let a = CABasicAnimation(keyPath: "transform.translation.y")
            a.fromValue = y - frames[i].minY; a.toValue = 0; a.duration = 0.65
            a.timingFunction = CAMediaTimingFunction(controlPoints: 0.3, 0, 0.1, 1)
            v.layer?.add(a, forKey: "trade")
        }
    }

    /// Updates only the row of a video whose progress changed. Returns false if there is no such row.
    func update(_ job: Job, status: String) -> Bool {
        guard let i = rows.firstIndex(where: { $0.id == "j:" + job.videoId }), case .job(let old, let on, _) = rows[i], old.state == job.state, old.asks == job.asks, old.order == job.order else { return false }
        rows[i] = .job(job, on: on, status: status)
        (live[i] as? ItemRow)?.update(job, status: status)
        return true
    }

    func scrollToTop() { contentView.scroll(to: .zero); reflectScrolledClipView(contentView) }
    /// Scrolls to a position between the start (0) and the end (1) of the list.
    func scroll(to part: CGFloat) { contentView.scroll(to: NSPoint(x: 0, y: max(0, doc.frame.height - contentView.bounds.height) * part)); reflectScrolledClipView(contentView) }
    func reloadThumbs() { for v in live.values { (v as? ItemRow)?.thumb?.load() } }

    private static let inset: CGFloat = 16
    private var placedWidth: CGFloat = 0
    private func place() {
        // On Macs that always show scroll bars, rows are narrower by the width of the bar.
        let w = contentSize.width
        placedWidth = w
        var y: CGFloat = 0
        frames = []
        var endsWithItem = false
        for row in rows {
            let h: CGFloat
            switch row {
            case .section:
                y += 16; h = 17
                frames.append(NSRect(x: ListView.inset, y: y, width: w - 32, height: h)); y += h + 8
                endsWithItem = false
            case .hint(let t):
                y += 16; h = TextStyle.small.string(t, color: .black).boundingRect(with: NSSize(width: w - 32, height: 10000), options: [.usesLineFragmentOrigin]).height.rounded(.up)
                frames.append(NSRect(x: ListView.inset, y: y, width: w - 32, height: h)); y += h + 8
                endsWithItem = true
            default:
                // Between the last active row and the next heading, keep only the heading's own spacing.
                h = ItemRow.height(row, width: w - 32 - 84)
                frames.append(NSRect(x: ListView.inset - 6, y: y, width: w - 32 + 12, height: h)); y += h + 2
                endsWithItem = true
            }
        }
        if endsWithItem { y -= 2 }
        y += 16
        doc.frame = NSRect(x: 0, y: 0, width: w, height: max(y, contentView.bounds.height))
        let s = empty.size(width: w)
        empty.frame = NSRect(x: 0, y: (contentView.bounds.height - s.height) / 2, width: w, height: s.height)
    }

    override func layout() {
        super.layout()
        if placedWidth != contentSize.width || doc.frame.height < contentView.bounds.height || !empty.isHidden {
            let moved = placedWidth != contentSize.width
            place()
            if moved { for (i, v) in live { v.frame = frames[i] } }
        }
        fill()
    }

    @objc private func scrolled() { fill() }

    private func view(at i: Int) -> NSView? { fill(); return live[i] }

    /// Creates only the visible rows and removes those far away.
    private func fill() {
        guard !dragging else { return }
        let seen = contentView.bounds.insetBy(dx: 0, dy: -240)
        for (i, f) in frames.enumerated() {
            let visible = f.maxY >= seen.minY && f.minY <= seen.maxY
            if visible, live[i] == nil {
                let v = make(rows[i]); v.frame = f; doc.addSubview(v); live[i] = v
            } else if !visible, let v = live[i], window?.firstResponder !== v {
                v.removeFromSuperview(); live[i] = nil
            }
        }
    }

    private func make(_ row: Row) -> NSView {
        switch row {
        case .section(let t):
            let l = Label(TextStyle.section.string(t, color: Color.sideMuted))
            l.setAccessibilityRole(.staticText)
            return l
        case .hint(let t): return Label(TextStyle.small.string(t, color: Color.sideMuted))
        default:
            let v = ItemRow(row, errorColor: errorColor)
            bind(v, row)
            return v
        }
    }

    /// Connects a row to its current contents and actions.
    private func bind(_ v: ItemRow, _ row: Row) {
        v.row = row
        v.onPress = { [weak self] in self?.onOpen?(row) }
        guard case .job(let j, _, let status) = row else { return }
        v.update(j, status: status)
        guard j.state == "waiting" else { return }
        v.onGrab = { [weak self, weak v] e in if let v { self?.grab(v, id: j.videoId, down: e) } }
        v.onNudge = { [weak self] step in self?.onNudge?(j.videoId, step) }
    }

    // ── Drag to reorder waiting videos. A line shows where the video will land ──
    private func grab(_ row: ItemRow, id: String, down: NSEvent) {
        guard let window else { return }
        let start = down.locationInWindow
        var moved = false
        var before: String?? = nil
        let mark = Box(background: Color.accent, radius: 1)
        var waiting: [(String, NSRect)] = []
        /// The other waiting videos and their positions.
        func others() -> [(String, NSRect)] {
            rows.enumerated().compactMap { i, r in
                guard case .job(let j, _, _) = r, j.state == "waiting", j.videoId != id else { return nil }
                return (j.videoId, frames[i])
            }
        }
        var cancelled = false
        window.trackEvents(matching: [.leftMouseDragged, .leftMouseUp, .keyDown], timeout: .infinity, mode: .eventTracking) { e, stop in
            guard let e else { return }
            if e.type == .keyDown { if e.keyCode == Key.escape { cancelled = true; stop.pointee = true }; return }
            let p = e.locationInWindow
            if !moved && hypot(p.x - start.x, p.y - start.y) < 4 { if e.type == .leftMouseUp { stop.pointee = true }; return }
            if e.type == .leftMouseUp { stop.pointee = true; return }
            // The video's turn came during the press and the row changed.
            if !moved, row.superview !== self.doc { cancelled = true; stop.pointee = true; return }
            // Use the positions from the start of the drag. The list may have changed during the press.
            if !moved {
                waiting = others()
                moved = true; self.dragging = true
                row.alphaValue = 0.85; row.layer?.zPosition = 1
                self.doc.addSubview(mark)
            }
            // Window coordinates start at the bottom, so moving up increases y.
            row.layer?.setAffineTransform(CGAffineTransform(translationX: 0, y: start.y - p.y))
            let y = self.doc.convert(p, from: nil).y
            let next = waiting.first { y < $0.1.midY }
            before = .some(next?.0)
            if let next { mark.frame = NSRect(x: 10, y: next.1.minY - 2, width: next.1.width, height: 2) }
            else if let lastOne = waiting.last { mark.frame = NSRect(x: 10, y: lastOne.1.maxY, width: lastOne.1.width, height: 2) }
            mark.isHidden = waiting.isEmpty
        }
        mark.removeFromSuperview()
        row.alphaValue = 1; row.layer?.zPosition = 0; row.layer?.setAffineTransform(.identity)
        dragging = false
        // Released without dragging, so it is a click.
        if !moved { if !cancelled { row.fire() }; return }
        // The list was not redrawn during the drag. If the drag was canceled, draw what changed in the meantime.
        quietUntil = CACurrentMediaTime() + 0.6
        if !cancelled, let b = before { onMove?(id, b) } else { onRedraw?() }
    }
}

/// A video row in the list.
@MainActor
final class ItemRow: Pressable {
    fileprivate(set) var row: Row
    override var pressId: String { row.id }
    private(set) var thumb: Thumb?
    private let title = Label(maxLines: 2), quote = Label(maxLines: 2), small = Label(), bar = Bar()
    /// Placeholders shown until the video details arrive.
    private var blank: [NSView] = []
    private let on: Bool
    private let errorColor: NSColor
    var onGrab: ((NSEvent) -> Void)?, onNudge: ((Int) -> Void)?

    static func titleText(_ t: String, words: String = "") -> NSAttributedString {
        let s = NSMutableAttributedString(attributedString: TextStyle.item.string(t, color: Color.text, lineBreak: .byWordWrapping))
        if !words.isEmpty { Marking.mark(s, words: words) }
        return s
    }

    static func quoteText(_ s: ScriptInfo) -> NSAttributedString? {
        guard let hit = s.hits.first else { return nil }
        let before = hit.before.count > 12 ? "…" + String(hit.before.suffix(10)) : hit.before
        let head = "\(Words.clock(hit.at)) \(before)"
        let out = NSMutableAttributedString(attributedString: TextStyle.small.string(head + hit.word + hit.after, color: Color.text))
        out.addAttribute(.backgroundColor, value: Color.mark, range: NSRange(location: (head as NSString).length, length: (hit.word as NSString).length))
        return out
    }

    private static let measure = Label(maxLines: 2)
    private static var heights: [String: CGFloat] = [:]
    static let smallLine = TextStyle.small.line
    /// The row height when the text column is `width` wide: the number of lines times the line height.
    static func height(_ row: Row, width: CGFloat) -> CGFloat {
        /// The height of text limited to two lines.
        func lines(_ a: NSAttributedString, _ line: CGFloat) -> CGFloat {
            measure.text = a
            return (measure.size(width: width).height / line).rounded() * line
        }
        let text: CGFloat
        switch row {
        case .job(let j, _, _): text = lines(titleText(j.title), TextStyle.item.line) + smallLine + (j.showsBar ? 9 : 0)
        case .library(let s, _):
            // Library titles are the same on every redraw, so remember the measured height.
            let key = "\(width)|\(s.title)"
            if let known = heights[key] { return known }
            let h = max(45, lines(titleText(s.title), TextStyle.item.line) + smallLine) + 10
            if heights.count > 20_000 { heights = [:] }
            heights[key] = h
            return h
        case .found(let s, _, let words): text = lines(titleText(s.title, words: words), TextStyle.item.line) + (quoteText(s).map { lines($0, smallLine) } ?? 0) + smallLine
        case .check: text = 38 + smallLine
        case .loading: return 45 + 20
        default: text = 0
        }
        return max(45, text) + 10
    }

    init(_ row: Row, errorColor: NSColor) {
        self.row = row; self.errorColor = errorColor
        switch row { case .job(_, let on, _), .check(_, let on, _), .library(_, let on), .found(_, let on, _): self.on = on; default: on = false }
        super.init(frame: .zero)
        radius = Radius.m
        switch row {
        case .job(let j, _, let status):
            thumb = Thumb(id: j.videoId)
            title.text = ItemRow.titleText(j.title); toolTip = j.title; label = j.title
            add(thumb!, title, small, bar)
            update(j, status: status)
        case .library(let s, _):
            thumb = Thumb(id: s.videoId)
            title.text = ItemRow.titleText(s.title); toolTip = s.title; label = s.title
            small.text = TextStyle.small.string(Words.dots(s.channel, Words.length(s.seconds)), color: Color.sideMuted, lineBreak: .byTruncatingTail)
            add(thumb!, title, small)
            bar.isHidden = true
        case .found(let s, _, let words):
            thumb = Thumb(id: s.videoId)
            title.text = ItemRow.titleText(s.title, words: words); toolTip = s.title; label = s.title
            if let q = ItemRow.quoteText(s) { quote.text = q; addSubview(quote) }
            small.text = TextStyle.small.string(Words.dots(s.channel, Words.length(s.seconds), s.count > 1 ? L("+{0} more", "\(s.count - 1)") : nil), color: Color.sideMuted, lineBreak: .byTruncatingTail)
            add(thumb!, title, small)
            bar.isHidden = true
        case .check(let c, _, let status):
            // The row shown as soon as a link is added. The title and thumbnail appear once the video details are fetched.
            addBlank()
            blank.forEach { pulse($0, delay: 0) }
            add(small)
            small.text = TextStyle.small.string(status, color: Color.sideMuted)
            label = "\(status): \(c.url)"
            bar.isHidden = true
        case .loading(let n):
            addBlank()
            isEnabled = false; alphaValue = 1
            setAccessibilityElement(false)
            pulse(self, delay: Double(n) * 0.15)
        default: break
        }
        refresh()
    }
    required init?(coder: NSCoder) { fatalError() }

    /// Placeholders for the thumbnail and two title lines.
    private func addBlank() {
        blank = [Radius.s, 5, 5].map { Box(background: Color.skeleton, radius: $0) }
        blank.forEach(addSubview)
    }

    /// Pulses gently.
    private func pulse(_ v: NSView, delay: Double) {
        guard !Motion.still else { return }
        v.wantsLayer = true
        let a = CAKeyframeAnimation(keyPath: "opacity")
        a.values = [1, 0.4, 1]; a.keyTimes = [0, 0.5, 1]; a.duration = 1.4; a.repeatCount = .infinity
        a.timingFunctions = [CAMediaTimingFunction(name: .easeInEaseOut), CAMediaTimingFunction(name: .easeInEaseOut)]
        a.beginTime = CACurrentMediaTime() + delay
        v.layer?.add(a, forKey: "loading")
    }

    func update(_ j: Job, status: String) {
        small.text = (j.asks ? TextStyle(weight: 600, size: 12, line: 12 * 1.45) : TextStyle.small).string(status, color: j.state == "failed" || j.asks ? errorColor : Color.sideMuted, lineBreak: .byTruncatingTail)
        if bar.isHidden == j.showsBar { needsLayout = true }
        bar.isHidden = !j.showsBar
        bar.value = j.percent / 100
    }

    override func refresh() { background = on ? Color.selected : hovered && isEnabled ? Color.hover : nil }

    override func layout() {
        super.layout()
        let x: CGFloat = 6 + 72 + 12, w = bounds.width - x - 6
        if !blank.isEmpty {
            let loading: Bool = { if case .loading = row { return true }; return false }()
            let top: CGFloat = loading ? 10 : (bounds.height - 45) / 2
            blank[0].frame = NSRect(x: 6, y: top, width: 72, height: 45)
            let block: CGFloat = loading ? 26 : 38 + ItemRow.smallLine, y0 = (bounds.height - block) / 2 + (loading ? 0 : 6)
            blank[1].frame = NSRect(x: x, y: y0, width: w, height: 9)
            blank[2].frame = NSRect(x: x, y: y0 + 17, width: w * 0.6, height: 9)
            if !loading { small.frame = NSRect(x: x, y: (bounds.height - block) / 2 + 38, width: w, height: ItemRow.smallLine) }
            return
        }
        thumb?.frame.origin = NSPoint(x: 6, y: ((bounds.height - 45) / 2).rounded())
        let th = title.size(width: w).height, qh = quote.superview == nil ? 0 : quote.size(width: w).height
        let block = th + qh + ItemRow.smallLine + (bar.isHidden ? 0 : 9)
        var y = ((bounds.height - block) / 2 * 2).rounded() / 2
        title.frame = NSRect(x: x, y: y, width: w, height: th); y += th
        if qh > 0 { quote.frame = NSRect(x: x, y: y, width: w, height: qh); y += qh }
        small.frame = NSRect(x: x, y: y, width: w, height: ItemRow.smallLine); y += ItemRow.smallLine
        if !bar.isHidden { bar.frame = NSRect(x: x, y: y + 4, width: w, height: 5) }
    }

    // A row opens on the press, like a Finder list, so a hand already moving to the next row doesn't lose the click.
    // A waiting video can be dragged to reorder it, so it opens when released without dragging.
    override func mouseDown(with e: NSEvent) { if let onGrab { onGrab(e) } else if isEnabled { fire() } }
    override func keyDown(with e: NSEvent) {
        // ⌥↑ and ⌥↓ change the order.
        guard let onNudge, e.modifierFlags.contains(.option), e.keyCode == Key.up || e.keyCode == Key.down else { super.keyDown(with: e); return }
        onNudge(e.keyCode == Key.up ? -1 : 1)
    }
}
