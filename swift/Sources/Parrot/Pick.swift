// Choosing one of a few: a box with an attached list, and the cards on the first screen.
import AppKit

/// Shows the chosen option. A click opens the list right below it.
@MainActor
final class PickBox: Pressable {
    struct Option { let value: String, title: String; var note: String? = nil }
    private let options: [Option], shown = Label(), note = Label(), icon = IconView(.down, color: Color.onControl)
    private let high: CGFloat, wide: Bool
    private(set) var value: String
    fileprivate var list: PickMenu?
    private var monitor: Any?
    var onPick: (String) -> Void = { _ in }
    var onClose: () -> Void = {}
    var isOpen: Bool { list != nil }

    /// With `wide`, the caller sets the width, and the note of the chosen option shows in the box too.
    init(_ options: [Option], value: String, label: String, high: CGFloat = 32, wide: Bool = false) {
        self.options = options; self.value = value; self.high = high; self.wide = wide
        super.init(frame: .zero)
        radius = Radius.m
        layer?.borderWidth = 1; layer?.borderColor = Color.line.cgColor
        add(shown, note, icon)
        self.label = label
        setAccessibilityRole(.popUpButton)
        let most = options.map { TextStyle.control.string($0.title, color: Color.text).size().width }.max() ?? 0
        setFrameSize(NSSize(width: ceil(most) + 12 + 8 + 18 + 8, height: high))
        onPress = { [unowned self] in isOpen ? close() : open() }
        draw()
        refresh()
    }
    required init?(coder: NSCoder) { fatalError() }

    private func draw() {
        let o = options.first { $0.value == value }
        shown.text = TextStyle.control.string(o?.title ?? "", color: Color.text)
        note.text = TextStyle.small.string(wide ? o?.note ?? "" : "", color: Color.muted)
        setAccessibilityValue(o?.title)
        needsLayout = true
    }
    override func refresh() { background = hovered && !isOpen ? NSColor(hex: 0xf8f9fa) : Color.field }
    override func layout() {
        super.layout()
        let s = shown.size(), n = note.size(), x = bounds.width - 8 - 18
        shown.frame = NSRect(x: 12, y: (bounds.height - s.height) / 2, width: s.width, height: s.height)
        icon.frame = NSRect(x: x, y: (bounds.height - 18) / 2, width: 18, height: 18)
        note.frame = NSRect(x: x - 8 - n.width, y: (bounds.height - n.height) / 2, width: n.width, height: n.height)
    }

    private func open() {
        // On the dialog, so that it can reach past the edge of the card
        var host = superview
        while let v = host, !(v is Sheet), v.superview != nil { host = v.superview }
        guard let host else { return }
        let list = PickMenu(options, value: value, least: bounds.width) { [unowned self] picked in
            close()
            guard picked != value else { return }
            value = picked; draw()
            onPick(picked)
        }
        let b = host.convert(bounds, from: self)
        list.frame.origin = NSPoint(x: b.maxX - list.frame.width, y: b.maxY - 1)
        // The corners that touch the box are square
        list.round(left: list.frame.width > bounds.width + 1)
        host.addSubview(list)
        self.list = list
        layer?.maskedCorners = [.layerMinXMinYCorner, .layerMaxXMinYCorner]
        setAccessibilityExpanded(true)
        refresh()
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .keyDown]) { [weak self] e in
            let left = MainActor.assumeIsolated { self?.take(e) ?? true }
            return left ? e : nil
        }
    }

    /// While the list is open, it gets the keys, and a click elsewhere only closes it. Returns whether the event goes on.
    private func take(_ e: NSEvent) -> Bool {
        guard let list, e.window === window else { return true }
        if e.type != .keyDown {
            if [list, self].contains(where: { $0.bounds.contains($0.convert(e.locationInWindow, from: nil)) }) { return true }
            close()
            return false
        }
        switch e.keyCode {
        case Key.down: list.move(1)
        case Key.up: list.move(-1)
        case Key.enter, Key.space: list.choose()
        case Key.escape, Key.tab: close()
        default: return true
        }
        return false
    }

    func close() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        list?.removeFromSuperview(); list = nil
        layer?.maskedCorners = [.layerMinXMinYCorner, .layerMaxXMinYCorner, .layerMinXMaxYCorner, .layerMaxXMaxYCorner]
        setAccessibilityExpanded(false)
        refresh()
        onClose()
    }
    override func viewWillMove(toWindow new: NSWindow?) { super.viewWillMove(toWindow: new); if new == nil { close() } }
}

/// The list below a `PickBox`.
@MainActor
fileprivate final class PickMenu: Box {
    private let clip = Box(background: Color.field)
    private var rows: [PickRow] = []
    private var at: Int

    init(_ options: [PickBox.Option], value: String, least: CGFloat, pick: @escaping (String) -> Void) {
        at = options.firstIndex { $0.value == value } ?? 0
        super.init(frame: .zero)
        rows = options.enumerated().map { i, o in PickRow(o, on: o.value == value, first: i == 0) { pick(o.value) } }
        let w = max(least, rows.map(\.fitting).max() ?? 0)
        setFrameSize(NSSize(width: w, height: CGFloat(rows.count) * 40 + 1))
        for (i, r) in rows.enumerated() { r.frame = NSRect(x: 0, y: CGFloat(i) * 40, width: w, height: 40); clip.addSubview(r) }
        clip.frame = bounds
        clip.radius = Radius.m; clip.layer?.masksToBounds = true
        clip.layer?.borderWidth = 1; clip.layer?.borderColor = Color.line.cgColor
        addSubview(clip)
        wantsLayer = true
        shadow = NSShadow()
        layer?.shadowColor = Color.text.cgColor; layer?.shadowOpacity = 0.15; layer?.shadowRadius = 12; layer?.shadowOffset = CGSize(width: 0, height: -8)
        layer?.masksToBounds = false; layer?.zPosition = 5
        setAccessibilityRole(.menu)
    }
    required init?(coder: NSCoder) { fatalError() }
    func round(left: Bool) { clip.layer?.maskedCorners = left ? [.layerMinXMinYCorner, .layerMinXMaxYCorner, .layerMaxXMaxYCorner] : [.layerMinXMaxYCorner, .layerMaxXMaxYCorner] }
    func move(_ step: Int) { rows[at].focused = false; at = (at + step + rows.count) % rows.count; rows[at].focused = true }
    func choose() { rows[at].onPress?() }
}

private final class PickRow: Pressable {
    var focused = false { didSet { refresh() } }
    let fitting: CGFloat
    private let on: Bool, mark = IconView(.check, color: Color.accent), title: Label, note: Label, line = Box(background: Color.line)
    init(_ o: PickBox.Option, on: Bool, first: Bool, onPress: @escaping () -> Void) {
        self.on = on
        title = Label(TextStyle.control.string(o.title, color: Color.text)); note = Label(TextStyle.small.string(o.note ?? "", color: Color.muted))
        fitting = 38 + title.size().width + (o.note == nil ? 0 : 20 + note.size().width) + 14
        super.init(frame: .zero)
        add(title, note, line)
        if on { addSubview(mark) }
        line.isHidden = first
        label = o.title
        self.onPress = onPress
        setAccessibilityRole(.menuItem)
        refresh()
    }
    required init?(coder: NSCoder) { fatalError() }
    override var acceptsFirstResponder: Bool { false }
    override func refresh() { background = hovered || focused ? Color.hover : on ? NSColor(hex: 0xf4f9ff) : nil }
    override func layout() {
        super.layout()
        let s = title.size(), n = note.size()
        mark.frame = NSRect(x: 12, y: 11, width: 18, height: 18)
        title.frame = NSRect(x: 38, y: (40 - s.height) / 2, width: s.width, height: s.height)
        note.frame = NSRect(x: bounds.width - 14 - n.width, y: (40 - n.height) / 2, width: n.width, height: n.height)
        line.frame = NSRect(x: 0, y: 0, width: bounds.width, height: 1)
    }
}

/// A label and a choice on one line.
@MainActor
final class SelectRow: Box {
    private let name: Label, box: PickBox
    var value: String { box.value }
    init(name: String, options: [PickBox.Option], value: String) {
        self.name = Label(TextStyle.meta.string(name, color: Color.muted))
        box = PickBox(options, value: value, label: name, high: 40, wide: true)
        super.init(frame: .zero)
        add(self.name, box)
    }
    required init?(coder: NSCoder) { fatalError() }
    override func layout() {
        super.layout()
        let n = name.size()
        name.frame = NSRect(x: 0, y: (bounds.height - n.height) / 2, width: n.width, height: n.height)
        box.frame = NSRect(x: 52, y: 0, width: bounds.width - 52, height: 40)
    }
}

/// A model to choose on the first screen.
final class ModelCard: Pressable {
    private let on: Bool, dot = Box(), name: Label, words: Label, more: Label, size: Label, star: Label?
    private let badge = Box(background: NSColor(hex: 0xe8f3ff), radius: 5)
    static let wide: CGFloat = 440

    init(name: String, words: String, more: String?, size: String, recommended: Bool, on: Bool, onPress: @escaping () -> Void) {
        self.on = on
        self.name = Label(TextStyle.setting.string(name, color: Color.text))
        self.words = Label(TextStyle.meta.string(words, color: Color.muted)); self.more = Label(TextStyle.meta.string(more ?? "", color: Color.muted))
        var style = TextStyle.meta; style.tabular = true
        self.size = Label(style.string(size, color: Color.muted))
        star = recommended ? Label(TextStyle.small.string(L("Recommended"), color: Color.accentPress)) : nil
        super.init(frame: NSRect(x: 0, y: 0, width: ModelCard.wide, height: 13 + 20 + 20 + (more == nil ? 0 : 20) + 13))
        radius = Radius.m
        layer?.borderWidth = 1; layer?.borderColor = (on ? Color.accent : Color.line).cgColor
        dot.radius = 9; dot.wantsLayer = true
        dot.layer?.borderWidth = on ? 5 : 1.5; dot.layer?.borderColor = (on ? Color.accent : NSColor(hex: 0xc3cad2)).cgColor
        add(dot, self.name, self.words, self.more, self.size)
        if let star { if on { badge.background = NSColor(hex: 0xd6e8ff) }; badge.addSubview(star); addSubview(badge) }
        label = name
        self.onPress = onPress
        setAccessibilityRole(.radioButton); setAccessibilityValue(on)
        refresh()
    }
    required init?(coder: NSCoder) { fatalError() }
    override func refresh() { background = on ? NSColor(hex: 0xf4f9ff) : hovered ? NSColor(hex: 0xf8f9fa) : Color.paper }
    override func layout() {
        super.layout()
        let n = name.size(), s = size.size(), x: CGFloat = 16 + 18 + 12
        dot.frame = NSRect(x: 16, y: 14, width: 18, height: 18)
        name.frame = NSRect(x: x, y: 13, width: n.width, height: n.height)
        size.frame = NSRect(x: bounds.width - 16 - s.width, y: 13, width: s.width, height: s.height)
        words.frame = NSRect(x: x, y: 33, width: bounds.width - x - 16, height: 20)
        more.frame = NSRect(x: x, y: 53, width: bounds.width - x - 16, height: 20)
        if let star {
            let t = star.size()
            badge.frame = NSRect(x: x + n.width + 7, y: 13 + (n.height - t.height - 2) / 2, width: t.width + 12, height: t.height + 2)
            star.frame = NSRect(x: 6, y: 1, width: t.width, height: t.height)
        }
    }
}
