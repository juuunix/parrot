// The main pane: notices at the top, then either a centered screen or the reading screen.
import AppKit

/// A shimmering line that shows where text or a title will appear.
final class Shimmer: Box {
    private let colors = CAGradientLayer()
    init(pale: Bool) {
        super.init(frame: .zero)
        radius = 6; layer?.masksToBounds = true
        let c: [UInt32] = pale ? [0xf4f8ff, 0xd9e8ff, 0xffe9b3, 0xd9e8ff, 0xf4f8ff] : [0xeaf2ff, 0xa9ccff, 0xffe3a0, 0xa9ccff, 0xeaf2ff]
        colors.colors = c.map { NSColor(hex: $0).cgColor }
        colors.locations = [0, 0.3, 0.5, 0.7, 1]
        colors.startPoint = CGPoint(x: 0, y: 0.5); colors.endPoint = CGPoint(x: 1, y: 0.5)
        layer?.addSublayer(colors)
    }
    required init?(coder: NSCoder) { fatalError() }
    override func layout() {
        super.layout()
        // The gradient is 2.2 times as wide as the view.
        let w = bounds.width * 2.2, span = w - bounds.width
        CATransaction.begin(); CATransaction.setDisableActions(true)
        colors.frame = NSRect(x: -span / 2, y: 0, width: w, height: bounds.height)
        CATransaction.commit()
        colors.removeAllAnimations()
        guard !Motion.still, bounds.width > 0 else { return }
        let a = CABasicAnimation(keyPath: "position.x")
        a.fromValue = w / 2 - span * 1.1; a.toValue = w / 2 + span * 0.1
        a.duration = 2.6; a.repeatCount = .infinity
        colors.add(a, forKey: "next")
    }
}

/// A one-line notice.
final class NoteView: Box {
    private let text = Label()
    let button: Button?
    init(_ string: NSAttributedString, bad: Bool = false, button: Button? = nil) {
        self.button = button
        super.init(frame: .zero)
        background = bad ? Color.errorSoft : Color.side; radius = Radius.m
        text.text = string
        addSubview(text)
        // Plain buttons in a notice get a white background. Blue ones stay blue.
        if let button { if button.kind == .plain { button.kind = .onNote }; addSubview(button) }
        setAccessibilityRole(.group)
    }
    required init?(coder: NSCoder) { fatalError() }
    static func text(_ s: String, bad: Bool = false, bold: String? = nil) -> NSAttributedString {
        let out = NSMutableAttributedString(), color = bad ? Color.error : Color.text
        if let bold { out.append(TextStyle(weight: 700, size: 13, line: 19.5).string(bold, color: color)); out.append(TextStyle.meta.string(" · ", color: color)) }
        out.append(TextStyle.meta.string(s, color: color))
        return out
    }
    func height(width: CGFloat) -> CGFloat {
        let tw = width - 32 - (button.map { $0.fitting.width + 16 } ?? 0)
        return max(text.size(width: tw).height, button?.fitting.height ?? 0) + 24
    }
    override func layout() {
        super.layout()
        let b = button?.fitting ?? .zero, tw = bounds.width - 32 - (button == nil ? 0 : b.width + 16), th = text.size(width: tw).height
        text.frame = NSRect(x: 16, y: (bounds.height - th) / 2, width: tw, height: th)
        button?.frame = NSRect(x: bounds.width - 16 - b.width, y: (bounds.height - b.height) / 2, width: b.width, height: b.height)
    }
}

/// A screen shown in the main pane.
@MainActor
protocol Body: NSView {
    /// Message screens are centered. The reading screen starts at the top.
    var centered: Bool { get }
    func height(width: CGFloat) -> CGFloat
    /// The header that stays in place while the text scrolls, and its distance from the top of the screen.
    var pinned: NSView? { get }
    var pinnedHome: CGFloat { get }
}

/// A centered screen. From the top: image, title, text, bar and a row of buttons.
@MainActor
final class CenterBody: Box, Body {
    let centered = true
    var pinned: NSView? { nil }
    var pinnedHome: CGFloat { 0 }
    var top: NSView?
    let title = Label(maxLines: 0)
    private(set) var blank: [Shimmer] = []
    let text = Label()
    var bar: Bar?
    var buttons: [NSView] = []
    var custom: NSView?
    var maxWidth: CGFloat = 460
    /// A title below an image always takes the space of two lines, even if it needs only one.
    private var twoLines: Bool { top is Bubbles || top is Thumb }
    /// `below` is the space under the view.
    private var parts: [(view: NSView, height: CGFloat, below: CGFloat)] = []

    init() { super.init(frame: .zero); title.isHidden = true; text.isHidden = true }
    required init?(coder: NSCoder) { fatalError() }

    func setTitle(_ s: String?, fresh: Bool = false) {
        blank.forEach { $0.removeFromSuperview() }; blank = []
        title.isHidden = s == nil
        if let s { title.maxLines = twoLines ? 2 : 0; title.text = TextStyle.app.string(s, color: Color.text, align: .center) }
        if fresh { title.appear() }
        needsLayout = true
    }
    /// Two placeholder lines until the title is known.
    func setBlankTitle() {
        title.isHidden = true
        if blank.isEmpty { blank = [Shimmer(pale: true), Shimmer(pale: true)]; blank.forEach(addSubview) }
        needsLayout = true
    }
    func setText(_ s: String?, color: NSColor = Color.muted, tabular: Bool = false) {
        text.isHidden = s == nil
        var style = TextStyle.meta; style.tabular = tabular
        if let s { text.text = style.string(s, color: color, align: .center) }
        needsLayout = true
        superview?.needsLayout = true
    }

    /// Adds the parts in order. `scope` says which video the buttons belong to (see Pressable.scope).
    func build(scope: String = "") {
        for case let b as Pressable in buttons { b.scope = scope }
        removeAll()
        if let top { addSubview(top) }
        add(title, text)
        blank.forEach(addSubview)
        if let bar { addSubview(bar) }
        if let custom { addSubview(custom) }
        buttons.forEach(addSubview)
        needsLayout = true
    }

    /// Recomputes `parts` and returns the total height.
    private func plan(width: CGFloat) -> CGFloat {
        let w = min(maxWidth, width)
        parts = []
        if let top { parts.append((top, top.frame.height, top is Label ? 18 : 0)) }
        if !title.isHidden || !blank.isEmpty {
            let lh = TextStyle.app.line
            let h = title.isHidden || twoLines ? lh * 2 : title.size(width: w).height
            if !parts.isEmpty { parts[parts.count - 1].below = 16 }
            parts.append((title, h, 8))
        }
        if !text.isHidden { parts.append((text, text.size(width: w).height, 16)) }
        if let bar { parts.append((bar, 5, 24)) }
        if let custom { parts.append((custom, custom.frame.height, 16)) }
        if !buttons.isEmpty { parts.append((buttons[0], buttons.map { $0.frame.height }.max() ?? 0, 0)) }
        if !parts.isEmpty { parts[parts.count - 1].below = 0 }
        return parts.reduce(0) { $0 + $1.height + $1.below }
    }

    func height(width: CGFloat) -> CGFloat { plan(width: width) }

    override func layout() {
        super.layout()
        _ = plan(width: bounds.width)
        let w = min(maxWidth, bounds.width), x0 = (bounds.width - w) / 2
        var y: CGFloat = 0
        for (v, h, gap) in parts {
            if v === title {
                if title.isHidden {
                    // Space the two lines evenly.
                    let free = (h - 22) / 3
                    blank[0].frame = NSRect(x: (bounds.width - 240) / 2, y: y + free, width: 240, height: 11)
                    blank[1].frame = NSRect(x: (bounds.width - 150) / 2, y: y + free * 2 + 11, width: 150, height: 11)
                } else { title.frame = NSRect(x: x0, y: y, width: w, height: h) }
            } else if v === text { text.frame = NSRect(x: x0, y: y, width: w, height: h) }
            else if v === bar { v.frame = NSRect(x: (bounds.width - 280) / 2, y: y, width: 280, height: 5) }
            else if !buttons.isEmpty && v === buttons[0] {
                let total = buttons.reduce(0) { $0 + $1.frame.width } + CGFloat(buttons.count - 1) * 12
                var x = ((bounds.width - total) / 2).rounded()
                for b in buttons { b.frame.origin = NSPoint(x: x, y: y); x += b.frame.width + 12 }
            } else { v.frame.origin = NSPoint(x: ((bounds.width - v.frame.width) / 2).rounded(), y: y) }
            y += h + gap
        }
    }
}

/// The main pane. One scrolling page holds the notices and one screen.
@MainActor
final class MainView: NSScrollView {
    let page = Box()
    private var notes: [NoteView] = []
    private(set) var body: (any Body)?
    private let line = Box(background: Color.line), cover = Box(background: Color.paper)
    /// When the sidebar is folded, the text moves to the center.
    var folded = false { didSet { needsLayout = true } }
    static let pad: CGFloat = 24, top: CGFloat = 41
    /// Whether to clip text that goes outside the pane.
    var clips = true { didSet { contentView.clipsToBounds = clips } }

    init() {
        super.init(frame: .zero)
        drawsBackground = true; backgroundColor = Color.paper
        plain()
        documentView = page
        contentView.postsBoundsChangedNotifications = true
        contentView.clipsToBounds = true
        NotificationCenter.default.addObserver(self, selector: #selector(scrolled), name: NSView.boundsDidChangeNotification, object: contentView)
        cover.isHidden = true; line.isHidden = true
    }
    required init?(coder: NSCoder) { fatalError() }

    var sidePad: CGFloat { folded ? max(MainView.pad, (bounds.width - 760) / 2) : MainView.pad }
    /// The width for the text. On Macs that always show scroll bars, it is narrower by the width of the bar.
    var column: CGFloat { inner - sidePad * 2 }
    /// If the text is long enough to surely need a scroll bar, leave room for it from the start. This avoids laying out long text twice.
    private var inner: CGFloat {
        let long = (body as? ReadBody).map { $0.text.paras.count > 30 } ?? false
        guard long, NSScroller.preferredScrollerStyle == .legacy else { return contentSize.width }
        return bounds.width - NSScroller.scrollerWidth(for: .regular, scrollerStyle: .legacy)
    }
    var scrollTop: CGFloat {
        get { contentView.bounds.origin.y }
        set { contentView.scroll(to: NSPoint(x: 0, y: max(0, min(newValue, page.frame.height - contentView.bounds.height)))); reflectScrolledClipView(contentView) }
    }
    /// Whether the view is scrolled to the end. New text is followed only then.
    var atEnd: Bool { scrollTop > 0 && page.frame.height - scrollTop - contentView.bounds.height < 24 }
    func scrollToEnd() { scrollTop = page.frame.height }

    func setNotes(_ new: [NoteView]) { notes.forEach { $0.removeFromSuperview() }; notes = new; new.forEach(page.addSubview); relayout() }

    func show(_ new: (any Body)?) {
        body?.pinned?.removeFromSuperview()
        body?.removeFromSuperview()
        body = new
        cover.removeFromSuperview(); line.removeFromSuperview()
        if let new { page.addSubview(new) }
        page.add(cover, line)
        if let p = new?.pinned { page.addSubview(p) }
        relayout()
    }

    override func layout() { super.layout(); (body as? ReadBody)?.inset = sidePad; relayout() }

    /// Recomputes the page size and positions. Also called when text is added.
    func relayout() {
        let before = inner
        place()
        // If longer text brings up a scroll bar, the width shrinks. Lay out once more at that width.
        if inner != before { place() }
    }

    private func place() {
        let w = column, x = sidePad, view = contentView.bounds.height
        var y = MainView.top
        for n in notes { let h = n.height(width: w); n.frame = NSRect(x: x, y: y, width: w, height: h); y += h + 16 }
        guard let body else { page.frame = NSRect(x: 0, y: 0, width: bounds.width, height: view); return }
        let h = body.height(width: w)
        if body.centered {
            // Center it in the remaining space. If it does not fit, start from the top.
            let free = view - y - MainView.top
            body.frame = NSRect(x: x, y: y + max(0, ((free - h) / 2).rounded()), width: w, height: h)
            page.frame = NSRect(x: 0, y: 0, width: bounds.width, height: max(view, y + h + MainView.top))
        } else {
            body.frame = NSRect(x: x, y: y, width: w, height: h)
            page.frame = NSRect(x: 0, y: 0, width: bounds.width, height: max(view, y + h + MainView.pad))
        }
        body.needsLayout = true
        body.layoutSubtreeIfNeeded()
        stick()
    }

    @objc private func scrolled() { stick() }

    /// The header stays at its first position (41 from the top of the window) while the text scrolls. Any higher, and the window drag
    /// strip (DragStrip) would cover its buttons. Once text reaches it, fill the area up to the window edge and draw a line below.
    private func stick() {
        guard let body, let pinned = body.pinned else { cover.isHidden = true; line.isHidden = true; return }
        let home = body.frame.minY + body.pinnedHome, at = max(home, scrollTop + MainView.top)
        pinned.frame = NSRect(x: 0, y: at, width: inner, height: pinned.frame.height)
        let touched = at >= home + 12
        cover.isHidden = !touched; line.isHidden = !touched
        cover.frame = NSRect(x: 0, y: at - MainView.top, width: inner, height: MainView.top + pinned.frame.height + 13)
        line.frame = NSRect(x: 0, y: cover.frame.maxY, width: inner, height: 1)
    }
}
