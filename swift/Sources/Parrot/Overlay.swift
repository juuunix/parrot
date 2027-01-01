// Things that float above the UI: toasts, dialogs and the More menu.
import AppKit

private func floatShadow(_ v: NSView) {
    v.wantsLayer = true
    v.shadow = NSShadow()
    v.layer?.shadowColor = NSColor(hex: 0x191f28).cgColor
    v.layer?.shadowOpacity = 0.16; v.layer?.shadowRadius = 14; v.layer?.shadowOffset = CGSize(width: 0, height: -8)
    v.layer?.masksToBounds = false
}

/// An underlined, text-only button.
final class TextButton: Pressable {
    private let text = Label()
    let ring: RingView?
    init(_ title: String, ring: Bool, onPress: @escaping () -> Void) {
        self.ring = ring ? RingView() : nil
        super.init(frame: .zero)
        var a = TextStyle.control.attributes(color: Color.paper)
        a[.underlineStyle] = NSUnderlineStyle.single.rawValue
        text.text = NSAttributedString(string: title, attributes: a)
        label = title
        self.onPress = onPress
        addSubview(text)
        if let r = self.ring { addSubview(r) }
        // 6 points of padding on each side of the text.
        let s = text.size()
        setFrameSize(NSSize(width: s.width + 12 + (ring ? 22 : 0), height: max(s.height, 16)))
        text.frame = NSRect(x: 6 + (ring ? 22 : 0), y: (frame.height - s.height) / 2, width: s.width, height: s.height)
        self.ring?.frame = NSRect(x: 6, y: (frame.height - 16) / 2, width: 16, height: 16)
    }
    required init?(coder: NSCoder) { fatalError() }
}

/// A circle that shows the time left.
final class RingView: NSView {
    var left: CGFloat = 1 { didSet { needsDisplay = true } }
    override var isFlipped: Bool { true }
    override func draw(_ dirty: NSRect) {
        guard let g = NSGraphicsContext.current?.cgContext else { return }
        g.setLineWidth(2); g.setLineCap(.butt)
        g.setStrokeColor(Color.paper.withAlphaComponent(0.3).cgColor)
        g.strokeEllipse(in: NSRect(x: 2, y: 2, width: 12, height: 12))
        // Draw clockwise from the top, only as much as is left.
        g.setStrokeColor(Color.paper.cgColor)
        g.addArc(center: CGPoint(x: 8, y: 8), radius: 6, startAngle: -.pi / 2, endAngle: -.pi / 2 + 2 * .pi * max(0, min(1, left)), clockwise: false)
        g.strokePath()
    }
}

/// Shows the result of the last action at the bottom for 5 seconds.
@MainActor
final class ToastView: Box {
    let button: TextButton?
    /// Another choice, to the left of the button.
    let second: TextButton?
    private let text = Label()
    let said: String
    private(set) var hovering = false
    private var area: NSTrackingArea?
    init(_ string: String, label: String?, ring: Bool, act: (() -> Void)?, second other: (String, () -> Void)? = nil, hide: @escaping () -> Void) {
        said = string
        second = other.map { o in TextButton(o.0, ring: false) { hide(); o.1() } }
        button = label.flatMap { l in l.isEmpty ? nil : TextButton(l, ring: ring) { hide(); act?() } }
        super.init(frame: .zero)
        background = Color.text; radius = Radius.m
        floatShadow(self)
        text.text = TextStyle.control.string(string, color: Color.paper)
        addSubview(text)
        for b in [second, button].compactMap({ $0 }) { addSubview(b); b.scope = string }
        setAccessibilityRole(.group)
    }
    required init?(coder: NSCoder) { fatalError() }
    func fit(max width: CGFloat) {
        let buttons = [second, button].compactMap { $0 }
        let bw = buttons.reduce(0) { $0 + $1.frame.width } + (buttons.isEmpty ? 0 : 16) + (buttons.count > 1 ? 4 : 0)
        let s = text.size(width: width - 32 - bw)
        setFrameSize(NSSize(width: s.width + 32 + bw, height: max(s.height, button?.frame.height ?? 0) + 20))
        text.frame = NSRect(x: 16, y: (frame.height - s.height) / 2, width: s.width, height: s.height)
        var x = 16 + s.width + 16
        for b in buttons { b.frame.origin = NSPoint(x: x, y: (frame.height - b.frame.height) / 2); x += b.frame.width + 4 }
    }
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let area { removeTrackingArea(area) }
        area = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self)
        addTrackingArea(area!)
    }
    override func mouseEntered(with e: NSEvent) { hovering = true }
    override func mouseExited(with e: NSEvent) { hovering = false }
}

/// One item in a dialog. The space above it overlaps with the space below the previous item, and the larger one wins.
struct SheetPart { let view: NSView, above: CGFloat, below: CGFloat, height: (CGFloat) -> CGFloat }

/// A dialog. Esc or a click outside closes it.
@MainActor
final class Sheet: Box {
    let card = Box(background: Color.field, radius: Radius.l)
    private var parts: [SheetPart] = []
    var onClose: (() -> Void)?
    var bottomPad: CGFloat = 24, topPad: CGFloat = 24
    /// The name read by VoiceOver.
    let name: String
    /// The video whose transcription this dialog asks to cancel, if any.
    var stopId: String?

    init(label: String) {
        name = label
        super.init(frame: .zero)
        background = NSColor.black.withAlphaComponent(0.1)
        floatShadow(card)
        addSubview(card)
        card.setAccessibilityRole(.group); card.setAccessibilityLabel(label)
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError() }

    func add(_ view: NSView, above: CGFloat = 0, below: CGFloat = 0, height: ((CGFloat) -> CGFloat)? = nil) {
        parts.append(SheetPart(view: view, above: above, below: below, height: height ?? { _ in view.frame.height }))
        card.addSubview(view)
        needsLayout = true
    }
    func title(_ s: String) { let l = Label(TextStyle.app.string(s, color: Color.text)); add(l, below: 12) { l.size(width: $0).height } }
    func text(_ s: String) { let l = Label(TextStyle.meta.string(s, color: Color.text)); add(l, above: 13, below: 13) { l.size(width: $0).height } }
    /// Text shown as is, such as file contents. Long text scrolls inside its box.
    func code(_ s: String) {
        let box = NSScrollView()
        box.drawsBackground = true; box.backgroundColor = Color.side; box.wantsLayer = true; box.layer?.cornerRadius = Radius.m; box.layer?.masksToBounds = true
        box.plain()
        let p = NSMutableParagraphStyle(); p.minimumLineHeight = 18; p.maximumLineHeight = 18; p.lineBreakMode = .byCharWrapping
        let t = NSTextView()
        t.isEditable = false; t.isSelectable = false; t.drawsBackground = false; t.textContainerInset = NSSize(width: 12, height: 12)
        t.textContainer?.lineFragmentPadding = 0
        t.textStorage?.setAttributedString(NSAttributedString(string: s, attributes: [.font: TextStyle.mono.font, .foregroundColor: Color.text, .paragraphStyle: p]))
        t.isVerticallyResizable = true; t.autoresizingMask = [.width]
        box.documentView = t
        add(box, above: 12, below: 12) { w in
            t.frame.size.width = w
            t.layoutManager?.ensureLayout(for: t.textContainer!)
            return min(170, ceil((t.layoutManager?.usedRect(for: t.textContainer!).height ?? 0)) + 24)
        }
    }
    /// A row of buttons aligned to the right.
    func row(_ buttons: [Button]) {
        let box = Box()
        buttons.forEach(box.addSubview)
        box.onLayout = { b in
            var x = b.bounds.width
            for v in buttons.reversed() { x -= v.frame.width; v.frame.origin = NSPoint(x: x, y: 0); x -= 12 }
        }
        add(box, above: 16) { _ in 32 }
    }

    func close() {
        let (host, window) = (superview, self.window)
        removeFromSuperview()
        // If another dialog remains below, give it the keyboard back so that Esc and Tab keep working.
        if let below = host?.subviews.last(where: { $0 is Sheet }) { window?.makeFirstResponder(below) }
        onClose?()
    }

    override func layout() {
        super.layout()
        let w = min(520, bounds.width - 32), inner = w - 48
        var y = topPad, gap: CGFloat = 0
        for (i, p) in parts.enumerated() {
            if i > 0 { y += max(gap, p.above) }
            let h = p.height(inner)
            p.view.frame = NSRect(x: 24, y: y, width: inner, height: h)
            y += h; gap = p.below
        }
        y += bottomPad
        card.frame = NSRect(x: ((bounds.width - w) / 2).rounded(), y: ((bounds.height - y) / 2).rounded(), width: w, height: y)
    }

    override func mouseDown(with e: NSEvent) { if !card.frame.contains(convert(e.locationInWindow, from: nil)) { close() } }
    override func cancelOperation(_ sender: Any?) { close() }
    override var acceptsFirstResponder: Bool { true }
    override func keyDown(with e: NSEvent) {
        if e.keyCode == Key.escape { close(); return }
        // Tab cycles through the buttons in the dialog and never reaches the UI behind it.
        guard e.keyCode == Key.tab else { return }
        let all = pressables(in: card)
        guard !all.isEmpty else { return }
        let back = e.modifierFlags.contains(.shift)
        let at = all.firstIndex { $0 === window?.firstResponder } ?? (back ? 0 : -1)
        window?.makeFirstResponder(all[(at + (back ? all.count - 1 : 1)) % all.count])
    }
    private func pressables(in v: NSView) -> [Pressable] {
        v.subviews.flatMap { s -> [Pressable] in
            if let p = s as? Pressable, p.acceptsFirstResponder, !p.isHidden { return [p] }
            return pressables(in: s)
        }
    }
    override func scrollWheel(with e: NSEvent) {}
}

/// The More menu.
@MainActor
final class MenuView: Box {
    private var items: [MenuItem] = []
    /// The chosen row. It is not highlighted until the keyboard is used.
    private var chosen = 0, shown = false
    private func mark() { for (i, v) in items.enumerated() { v.focused = shown && i == chosen } }
    var onClose: ((Bool) -> Void)?

    init(_ entries: [(String, () -> Void)?]) {
        super.init(frame: .zero)
        background = Color.field; radius = Radius.l
        layer?.borderColor = Color.line.cgColor; layer?.borderWidth = 1
        floatShadow(self)
        setAccessibilityRole(.menu); setAccessibilityLabel(L("More"))
        var y: CGFloat = 6
        for e in entries {
            guard let (title, act) = e else {
                let line = Box(background: Color.line)
                line.frame = NSRect(x: 14, y: y + 5, width: 160 - 28, height: 1)
                addSubview(line); y += 11
                continue
            }
            let item = MenuItem(title) { [weak self] in self?.onClose?(true); act() }
            item.frame = NSRect(x: 6, y: y, width: 148, height: item.frame.height)
            addSubview(item); items.append(item); y += item.frame.height
        }
        setFrameSize(NSSize(width: 160, height: y + 6))
    }
    required init?(coder: NSCoder) { fatalError() }

    override var acceptsFirstResponder: Bool { true }
    override func keyDown(with e: NSEvent) {
        switch e.keyCode {
        case Key.down: chosen = (chosen + 1) % items.count
        case Key.up: chosen = chosen <= 0 ? items.count - 1 : chosen - 1
        case Key.home: chosen = 0
        case Key.end: chosen = items.count - 1
        case Key.escape, Key.tab: onClose?(true); return
        case Key.enter, Key.space: if items.indices.contains(chosen) { items[chosen].onPress?() }; return
        default: super.keyDown(with: e); return
        }
        shown = true
        mark()
    }
    func focusFirst() { window?.makeFirstResponder(self) }
}

final class MenuItem: Pressable {
    var focused = false { didSet { refresh() } }
    init(_ title: String, onPress: @escaping () -> Void) {
        super.init(frame: .zero)
        radius = Radius.s
        let l = Label(TextStyle.control.string(title, color: Color.text))
        let s = l.size()
        setFrameSize(NSSize(width: 148, height: s.height + 14))
        l.frame = NSRect(x: 10, y: 7, width: s.width, height: s.height)
        addSubview(l)
        label = title
        self.onPress = onPress
        setAccessibilityRole(.menuItem)
    }
    required init?(coder: NSCoder) { fatalError() }
    override var acceptsFirstResponder: Bool { false }
    override func refresh() { background = hovered || focused ? Color.hover : nil }
}

/// One row in settings. Name and description on the left, a button or switch on the right.
@MainActor
final class SettingRow: Box {
    struct Content {
        let name: String
        /// To the right of the name.
        var right: NSView?
        /// The description below the name.
        var small: NSAttributedString?
        /// To the right of the description.
        var more: NSView?
        /// Takes the full width at the bottom.
        var wide: NSView?
    }
    private let line = Box(background: Color.line)
    private let draw: () -> Content
    private let name = Label(), small = Label()
    private var right: NSView?, more: NSView?, wide: NSView?

    init(_ draw: @escaping () -> Content) {
        self.draw = draw
        super.init(frame: .zero)
        redraw()
    }
    required init?(coder: NSCoder) { fatalError() }

    func redraw() {
        // Don't take away the list the user is choosing from. Catch up once it closes
        if let box = right as? PickBox, box.isOpen {
            box.onClose = { [weak self] in DispatchQueue.main.async { self?.redraw() } }
            return
        }
        removeAll()
        let d = draw()
        name.text = TextStyle.setting.string(d.name, color: Color.text)
        right = d.right; more = d.more; wide = d.wide
        small.isHidden = d.small == nil
        if let s = d.small { small.text = s }
        add(line, name, small)
        [right, more, wide].compactMap { $0 }.forEach(addSubview)
        needsLayout = true
        // The row may be taller now, and the dialog around the card is what places the rows
        superview?.superview?.needsLayout = true
    }

    /// Heights of the name line, the description line and the bottom line.
    private func plan(_ w: CGFloat) -> (first: CGFloat, second: CGFloat, wide: CGFloat) {
        let rw = right?.frame.width ?? 0, left = w - (rw > 0 ? rw + 16 : 0)
        let first = max(name.size(width: left).height, right?.frame.height ?? 0)
        let mw = more?.frame.width ?? 0
        let second = max(small.isHidden ? 0 : small.size(width: w - max(rw, mw) - 16).height, more?.frame.height ?? 0)
        return (first, second, wide == nil ? 0 : 5 + 4 + 4)
    }
    func height(_ w: CGFloat) -> CGFloat {
        let p = plan(w)
        return 16 + p.first + (p.second > 0 ? 4 + p.second : 0) + p.wide + 16
    }

    override func layout() {
        super.layout()
        let w = bounds.width, (first, second, _) = plan(w)
        line.frame = NSRect(x: 0, y: 0, width: w, height: 1)
        let nh = name.size(width: w).height
        name.frame = NSRect(x: 0, y: 16 + (first - nh) / 2, width: w - (right?.frame.width ?? 0) - 16, height: nh)
        if let right { right.frame.origin = NSPoint(x: w - right.frame.width, y: 16 + (first - right.frame.height) / 2) }
        var y = 16 + first + 4
        if second > 0 {
            let mw = more?.frame.width ?? 0, sw = w - max(right?.frame.width ?? 0, mw) - 16
            let sh = small.isHidden ? 0 : small.size(width: sw).height
            small.frame = NSRect(x: 0, y: y + (second - sh) / 2, width: sw, height: sh)
            if let more { more.frame.origin = NSPoint(x: w - mw, y: y + (second - more.frame.height) / 2) }
            y += second + 4
        }
        if let wide { wide.frame = NSRect(x: 0, y: y + 4, width: w, height: 5) }
    }
}
