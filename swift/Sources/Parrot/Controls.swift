// Controls shared by several screens.
import AppKit

/// Keyboard keys, by position rather than character. On a Korean layout, the F key types a Korean letter.
enum Key {
    static let s: UInt16 = 1, f: UInt16 = 3
    static let enter: UInt16 = 36, tab: UInt16 = 48, space: UInt16 = 49, escape: UInt16 = 53
    static let home: UInt16 = 115, end: UInt16 = 119, down: UInt16 = 125, up: UInt16 = 126
}

/// A view whose origin is at the top.
class Box: NSView {
    override var isFlipped: Bool { true }
    var background: NSColor? { didSet { wantsLayer = true; layer?.backgroundColor = background?.cgColor } }
    var radius: CGFloat = 0 { didSet { wantsLayer = true; layer?.cornerRadius = radius } }
    /// Called on every layout.
    var onLayout: ((Box) -> Void)?
    override func layout() { super.layout(); onLayout?(self) }
    convenience init(background: NSColor?, radius: CGFloat = 0) {
        self.init(frame: .zero)
        self.background = background; self.radius = radius
        // didSet is not called during initialization.
        wantsLayer = true
        layer?.backgroundColor = background?.cgColor; layer?.cornerRadius = radius
    }
}

/// Text. With a line limit, text that does not fit is cut with "…".
final class Label: NSView {
    private let storage = NSTextStorage(), manager = NSLayoutManager(), container = NSTextContainer()
    var text: NSAttributedString { get { storage } set { storage.setAttributedString(newValue); needsDisplay = true; invalidateIntrinsicContentSize() } }
    var maxLines = 0 { didSet { container.maximumNumberOfLines = maxLines; container.lineBreakMode = maxLines > 0 ? .byTruncatingTail : .byWordWrapping } }

    init(_ text: NSAttributedString = NSAttributedString(), maxLines: Int = 0) {
        super.init(frame: .zero)
        container.lineFragmentPadding = 0
        manager.addTextContainer(container)
        storage.addLayoutManager(manager)
        manager.usesFontLeading = false
        self.maxLines = maxLines
        container.maximumNumberOfLines = maxLines
        if maxLines > 0 { container.lineBreakMode = .byTruncatingTail }
        storage.setAttributedString(text)
    }
    required init?(coder: NSCoder) { fatalError() }

    override var isFlipped: Bool { true }

    /// The size at this width.
    func size(width: CGFloat = .greatestFiniteMagnitude) -> NSSize {
        container.size = NSSize(width: width, height: .greatestFiniteMagnitude)
        manager.ensureLayout(for: container)
        let used = manager.usedRect(for: container)
        return NSSize(width: ceil(used.maxX), height: ceil(used.height))
    }

    /// The rectangle the text really occupies. Used to animate it from one place to another.
    func inkRect() -> NSRect {
        container.size = NSSize(width: bounds.width, height: .greatestFiniteMagnitude)
        manager.ensureLayout(for: container)
        return manager.usedRect(for: container)
    }

    override func draw(_ dirty: NSRect) {
        container.size = NSSize(width: bounds.width, height: .greatestFiniteMagnitude)
        let glyphs = manager.glyphRange(for: container)
        manager.drawBackground(forGlyphRange: glyphs, at: .zero)
        manager.drawGlyphs(forGlyphRange: glyphs, at: .zero)
    }

    override func setFrameSize(_ s: NSSize) { let changed = s.width != frame.width; super.setFrameSize(s); if changed { needsDisplay = true } }
    override func accessibilityRole() -> NSAccessibility.Role? { .staticText }
    override func accessibilityValue() -> Any? { storage.string }
    override func isAccessibilityElement() -> Bool { true }
}

/// One icon, drawn with lines in an 18×18 box.
final class IconView: NSView {
    var icon: Icon { didSet { needsDisplay = true } }
    var color: NSColor { didSet { needsDisplay = true } }
    var stroke: CGFloat
    init(_ icon: Icon, color: NSColor, stroke: CGFloat = 1.8) { self.icon = icon; self.color = color; self.stroke = stroke; super.init(frame: NSRect(x: 0, y: 0, width: 18, height: 18)) }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirty: NSRect) {
        guard let g = NSGraphicsContext.current?.cgContext else { return }
        g.addPath(icon.path)
        g.setStrokeColor(color.cgColor); g.setLineWidth(stroke); g.setLineCap(.round); g.setLineJoin(.round)
        g.strokePath()
    }
}

/// Base for anything that can be pressed. Tracks hover, press and keyboard focus.
class Pressable: Box {
    var onPress: (() -> Void)?
    #if !INSTALLED
    /// (Dev only) Counts the presses that took effect.
    static var fired: ((Pressable) -> Void)?
    #endif
    var isEnabled = true { didSet { alphaValue = isEnabled ? 1 : disabledAlpha; refresh() } }
    var disabledAlpha: CGFloat = 0.45
    private(set) var hovered = false, pressed = false
    var label = "" { didSet { setAccessibilityLabel(label); toolTip = tip ? label : nil } }
    var tip = false
    private var area: NSTrackingArea?
    private let ring = CAShapeLayer()

    override init(frame: NSRect) { super.init(frame: frame); wantsLayer = true; layer?.masksToBounds = false; setAccessibilityElement(true); setAccessibilityRole(.button) }
    required init?(coder: NSCoder) { fatalError() }

    func refresh() {}

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let area { removeTrackingArea(area) }
        area = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self)
        addTrackingArea(area!)
    }
    override func mouseEntered(with e: NSEvent) { hovered = true; refresh() }
    override func mouseExited(with e: NSEvent) { hovered = false; refresh() }
    /// Forgets the hover after the control has moved away from under the mouse. macOS doesn't report that as an exit.
    func checkHover() {
        guard hovered, let window, !bounds.contains(convert(window.mouseLocationOutsideOfEventStream, from: nil)) else { return }
        hovered = false; refresh()
    }
    override func mouseDown(with e: NSEvent) { guard isEnabled else { return }; pressed = true; refresh() }
    override func mouseUp(with e: NSEvent) {
        guard pressed else { return }
        pressed = false; refresh()
        if bounds.contains(convert(e.locationInWindow, from: nil)) { fire() }
    }
    // This view takes the click even when it lands on the text or image inside. For the first click on a background window,
    // macOS asks only the innermost view whether it accepts it, and those views do not.
    override func hitTest(_ p: NSPoint) -> NSView? { super.hitTest(p) == nil ? nil : self }

    // ── If the UI is redrawn during a press, macOS never delivers the mouse-up. If the same control reappears in the same place, it takes over the press ──
    /// Identifies the same control. `scope` separates controls that look and read the same but belong to different videos.
    var pressId: String { "\(type(of: self))|\(scope)|\(label)" }
    var scope = ""
    private static var orphan: (id: String, window: NSWindow, monitor: Any?)?
    override func viewWillMove(toWindow new: NSWindow?) {
        super.viewWillMove(toWindow: new)
        guard pressed, new == nil, let window else { return }
        pressed = false
        Pressable.letGo()
        Pressable.orphan = (pressId, window, NSEvent.addLocalMonitorForEvents(matching: [.leftMouseUp, .leftMouseDown]) { e in
            MainActor.assumeIsolated {
                guard let o = Pressable.orphan else { return }
                Pressable.letGo()
                guard e.type == .leftMouseUp, e.window === o.window, let root = o.window.contentView else { return }
                // A control that was just created may not be laid out yet.
                root.layoutSubtreeIfNeeded()
                var v = root.hitTest(root.superview?.convert(e.locationInWindow, from: nil) ?? e.locationInWindow)
                while let one = v, !(one is Pressable) { v = one.superview }
                if let now = v as? Pressable, now.pressId == o.id, now.isEnabled { now.fire() }
            }
            return e
        })
    }
    private static func letGo() { if let m = orphan?.monitor { NSEvent.removeMonitor(m) }; orphan = nil }

    func fire() {
        #if !INSTALLED
        Pressable.fired?(self)
        #endif
        onPress?()
    }
    override func acceptsFirstMouse(for e: NSEvent?) -> Bool { true }
    override var mouseDownCanMoveWindow: Bool { false }

    // Keyboard. With "Keyboard navigation" on in macOS, Tab moves the focus and Space or Enter presses.
    override var acceptsFirstResponder: Bool { isEnabled && NSApp.isFullKeyboardAccessEnabled }
    override var canBecomeKeyView: Bool { acceptsFirstResponder }
    override func becomeFirstResponder() -> Bool { drawRing(true); return true }
    override func resignFirstResponder() -> Bool { drawRing(false); return true }
    override func keyDown(with e: NSEvent) {
        guard e.keyCode == Key.space || e.keyCode == Key.enter else { super.keyDown(with: e); return }
        if isEnabled { onPress?() }
    }
    override func accessibilityPerformPress() -> Bool { guard isEnabled else { return false }; onPress?(); return true }

    private func drawRing(_ on: Bool) {
        ring.removeFromSuperlayer()
        guard on, let layer else { return }
        ring.path = CGPath(roundedRect: bounds.insetBy(dx: -3, dy: -3), cornerWidth: radius + 3, cornerHeight: radius + 3, transform: nil)
        ring.fillColor = nil; ring.strokeColor = Color.accent.cgColor; ring.lineWidth = 2
        layer.addSublayer(ring)
    }
}

/// A button with text.
final class Button: Pressable {
    enum Kind { case plain, primary, onNote, setup }
    var kind: Kind { didSet { refresh() } }
    var title: String { didSet { text.text = TextStyle.button.string(title, color: ink); label = title; needsLayout = true } }
    private let text = Label()
    private var ink: NSColor { kind == .primary ? .white : kind == .setup ? Color.text : Color.onControl }
    /// The height, and the padding on each side of the text.
    struct Size {
        let high: CGFloat, pad: CGFloat
        /// For buttons in a notice.
        static let note = Size(high: 34, pad: 16)
        /// For centered screens.
        static let center = Size(high: 40, pad: 20)
        /// For dialogs and settings.
        static let sheet = Size(high: 32, pad: 14)
    }
    private let measure: Size

    init(_ title: String, kind: Kind = .plain, size: Size = .note, onPress: (() -> Void)? = nil) {
        self.title = title; self.kind = kind; measure = size
        super.init(frame: .zero)
        radius = Radius.m
        self.onPress = onPress
        addSubview(text)
        text.text = TextStyle.button.string(title, color: ink)
        label = title
        setFrameSize(fitting)
        refresh()
    }
    required init?(coder: NSCoder) { fatalError() }

    var fitting: NSSize { NSSize(width: text.size().width + measure.pad * 2, height: measure.high) }

    override func refresh() {
        let on = hovered || pressed
        switch kind {
        case .plain: background = on ? Color.track : Color.side
        case .primary: background = on ? Color.accentPress : Color.accent
        case .onNote: background = on ? Color.track : Color.paper
        case .setup: background = on ? Color.side : Color.paper; layer?.borderColor = Color.line.cgColor; layer?.borderWidth = 1
        }
        text.text = TextStyle.button.string(title, color: ink)
    }

    override func layout() {
        super.layout()
        let s = text.size()
        text.frame = NSRect(x: ((bounds.width - s.width) / 2).rounded(), y: ((bounds.height - s.height) / 2).rounded(), width: s.width, height: s.height)
    }
}

/// A button with only an icon. It always needs a label.
final class IconButton: Pressable {
    let image: IconView
    /// True while its More menu is open.
    var open = false { didSet { refresh() } }
    var showsHover = true { didSet { refresh() } }

    init(_ icon: Icon, label: String, color: NSColor = Color.muted, onPress: (() -> Void)? = nil) {
        image = IconView(icon, color: color, stroke: 1.5)
        super.init(frame: NSRect(x: 0, y: 0, width: 32, height: 32))
        radius = Radius.m
        tip = true
        self.label = label
        self.onPress = onPress
        addSubview(image)
    }
    required init?(coder: NSCoder) { fatalError() }
    override func refresh() { background = showsHover && (hovered || open) ? Color.hover : nil }
    override func layout() { super.layout(); image.frame = NSRect(x: (bounds.width - 18) / 2, y: (bounds.height - 18) / 2, width: 18, height: 18) }
}

/// A progress bar.
final class Bar: Box {
    private let fill = CALayer()
    var value: CGFloat = 0 { didSet { needsLayout = true } }
    init() {
        super.init(frame: NSRect(x: 0, y: 0, width: 100, height: 5))
        background = Color.track; radius = 3
        layer?.masksToBounds = true
        fill.backgroundColor = Color.accent.cgColor; fill.cornerRadius = 3
        fill.actions = ["bounds": NSNull(), "position": NSNull(), "frame": NSNull()]
        layer?.addSublayer(fill)
    }
    required init?(coder: NSCoder) { fatalError() }
    override func layout() { super.layout(); fill.frame = NSRect(x: 0, y: 0, width: bounds.width * max(0, min(1, value)), height: bounds.height) }
}

/// An on/off switch. A click does not move it. `isOn` is set only after the change has really happened.
final class Switch: Pressable {
    var isOn = false { didSet { needsLayout = true; setAccessibilityValue(isOn) } }
    private let knob = CALayer()
    init(label: String) {
        super.init(frame: NSRect(x: 0, y: 0, width: 42, height: 25))
        radius = 12.5
        knob.backgroundColor = NSColor.white.cgColor; knob.cornerRadius = 10.5
        knob.actions = ["position": NSNull(), "frame": NSNull()]
        layer?.addSublayer(knob)
        self.label = label
        setAccessibilityRole(.checkBox)
        setAccessibilitySubrole(.switch)
    }
    required init?(coder: NSCoder) { fatalError() }
    override func layout() { super.layout(); background = isOn ? Color.accent : Color.line; knob.frame = NSRect(x: isOn ? 19 : 2, y: 2, width: 21, height: 21) }
}

/// A thumbnail. Without an image, only the background shows.
final class Thumb: Box {
    private(set) var id: String?
    private let picture = CALayer()
    private(set) var loaded = false
    /// Loads a thumbnail image. A loaded image is kept only while it is on screen.
    static var image: (String, CGFloat) -> CGImage? = { _, _ in nil }

    init(id: String?, width: CGFloat = 72, radius: CGFloat = Radius.s, background: NSColor = Color.track) {
        super.init(frame: NSRect(x: 0, y: 0, width: width, height: width * 10 / 16))
        self.background = background; self.radius = radius
        layer?.masksToBounds = true
        picture.contentsGravity = .resizeAspectFill
        picture.actions = ["contents": NSNull()]
        layer?.addSublayer(picture)
        self.id = id
        load()
    }
    required init?(coder: NSCoder) { fatalError() }
    override func layout() { super.layout(); CATransaction.begin(); CATransaction.setDisableActions(true); picture.frame = bounds; CATransaction.commit() }

    /// Thumbnails are downloaded a little later. If it was missing before, try again.
    func load() {
        guard !loaded, let id, let found = Thumb.image(id, frame.width * 2) else { return }
        picture.contents = found
        loaded = true
    }
}

/// A text field.
final class Field: Box, NSTextFieldDelegate {
    let input = PasteField()
    private let icon: IconView
    var onInput: (() -> Void)?, onEnter: (() -> Void)?, onEscape: (() -> Bool)?, onPaste: (() -> Void)?
    var bad = false { didSet { refresh() } }
    var isEnabled = true { didSet { input.isEnabled = isEnabled; alphaValue = isEnabled ? 1 : 0.55 } }
    private var focused = false { didSet { refresh() } }
    private let ring = CALayer()
    /// The text in the field, including characters still being composed.
    var value: String { get { input.currentEditor()?.string ?? input.stringValue } set { input.stringValue = newValue } }
    var trimmed: String { value.trimmingCharacters(in: .whitespacesAndNewlines) }

    init(icon: Icon, placeholder: String, label: String) {
        self.icon = IconView(icon, color: Color.sideMuted)
        super.init(frame: NSRect(x: 0, y: 0, width: 268, height: 37))
        background = Color.field; radius = Radius.m
        layer?.borderWidth = 1
        layer?.masksToBounds = false
        ring.borderColor = Color.accent.withAlphaComponent(0.2).cgColor; ring.borderWidth = 2; ring.cornerRadius = Radius.m + 2; ring.isHidden = true
        layer?.addSublayer(ring)
        input.isBordered = false; input.drawsBackground = false; input.focusRingType = .none
        input.font = TextStyle.control.font; input.textColor = Color.text
        input.placeholderAttributedString = NSAttributedString(string: placeholder, attributes: [.font: TextStyle.control.font, .foregroundColor: Color.sideMuted])
        input.cell?.usesSingleLineMode = true; input.cell?.isScrollable = true; input.cell?.wraps = false
        input.delegate = self
        input.setAccessibilityLabel(label)
        input.onPaste = { [weak self] in self?.onPaste?() }
        input.onFocus = { [weak self] on in self?.focused = on }
        input.onMarked = { [weak self] in self?.onInput?() }
        addSubview(self.icon); addSubview(input)
        refresh()
    }
    required init?(coder: NSCoder) { fatalError() }

    private func refresh() {
        layer?.borderColor = (bad ? Color.error : focused ? Color.accent : Color.line).cgColor
        ring.isHidden = !focused
    }

    override func layout() {
        super.layout()
        ring.frame = bounds.insetBy(dx: -2, dy: -2)
        icon.frame = NSRect(x: 12, y: (bounds.height - 18) / 2, width: 18, height: 18)
        let h = ceil(input.intrinsicContentSize.height)
        input.frame = NSRect(x: 42, y: ((bounds.height - h) / 2).rounded(), width: bounds.width - 54, height: h)
    }

    func controlTextDidChange(_ n: Notification) { onInput?() }
    func controlTextDidEndEditing(_ n: Notification) { focused = false }
    func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
        if sel == #selector(NSResponder.insertNewline(_:)) { onEnter?(); return true }
        if sel == #selector(NSResponder.cancelOperation(_:)) { return onEscape?() ?? false }
        return false
    }
    func focus() { window?.makeFirstResponder(input) }
    // Clicking the icon or the padding also puts the cursor in the field.
    override func hitTest(_ p: NSPoint) -> NSView? { let v = super.hitTest(p); return v === icon ? self : v }
    override func acceptsFirstMouse(for e: NSEvent?) -> Bool { true }
    override var mouseDownCanMoveWindow: Bool { false }
    override func mouseDown(with e: NSEvent) {
        // If the user is already typing, leave the composed characters and the selection alone.
        guard isEnabled, input.currentEditor() == nil else { return }
        focus()
        input.currentEditor()?.selectedRange = NSRange(location: (value as NSString).length, length: 0)
    }
}

/// An input that reports pastes and focus changes.
final class PasteField: NSTextField {
    var onPaste: (() -> Void)?, onFocus: ((Bool) -> Void)?
    /// Called when characters being composed change, as in Korean. macOS reports a text change only after composition ends.
    var onMarked: (() -> Void)?
    override func acceptsFirstMouse(for e: NSEvent?) -> Bool { true }
    override func becomeFirstResponder() -> Bool { let ok = super.becomeFirstResponder(); if ok { onFocus?(true) }; return ok }
    override func textDidEndEditing(_ n: Notification) { super.textDidEndEditing(n); onFocus?(false) }
}

/// The editor used while typing in a field. It detects pastes, and its context menu has only what can be done now,
/// without the items macOS would add.
final class FieldEditor: NSTextView {
    static let shared: FieldEditor = {
        let e = FieldEditor(frame: .zero)
        e.isFieldEditor = true; e.isRichText = false
        // Keep macOS from rewriting links and search words.
        e.isAutomaticSpellingCorrectionEnabled = false; e.isContinuousSpellCheckingEnabled = false; e.isGrammarCheckingEnabled = false
        e.isAutomaticTextReplacementEnabled = false; e.isAutomaticQuoteSubstitutionEnabled = false; e.isAutomaticDashSubstitutionEnabled = false
        e.isAutomaticTextCompletionEnabled = false; e.isAutomaticLinkDetectionEnabled = false
        return e
    }()
    override func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        super.setMarkedText(string, selectedRange: selectedRange, replacementRange: replacementRange)
        (delegate as AnyObject as? PasteField)?.onMarked?()
    }
    override func paste(_ sender: Any?) {
        super.paste(sender)
        // Wait until the pasted text is in the field.
        let field = delegate as AnyObject as? PasteField
        DispatchQueue.main.async { field?.onPaste?() }
    }
    override func menu(for e: NSEvent) -> NSMenu? {
        let chosen = selectedRange().length > 0, m = NSMenu()
        if chosen {
            m.addItem(withTitle: L("Cut"), action: #selector(cut(_:)), keyEquivalent: "")
            m.addItem(withTitle: L("Copy"), action: #selector(copy(_:)), keyEquivalent: "")
        }
        if NSPasteboard.general.string(forType: .string) != nil { m.addItem(withTitle: L("Paste"), action: #selector(paste(_:)), keyEquivalent: "") }
        return m.items.isEmpty ? nil : m
    }
}

/// A scroll bar with only a light gray knob and no track.
final class PlainScroller: NSScroller {
    override class var isCompatibleWithOverlayScrollers: Bool { true }
    override func drawKnobSlot(in slot: NSRect, highlight: Bool) {}
    override func drawKnob() {
        let r = rect(for: .knob).insetBy(dx: 4, dy: 2)
        NSColor(hex: 0xc1c7cf).setFill()
        NSBezierPath(roundedRect: r, xRadius: r.width / 2, yRadius: r.width / 2).fill()
    }
    override func draw(_ dirty: NSRect) { drawKnob() }
}

extension NSScrollView {
    /// Follows the macOS setting for when scroll bars show and changes only their look. Content is not pushed down for the title bar.
    func plain() {
        hasVerticalScroller = true
        autohidesScrollers = true
        verticalScroller = PlainScroller()
        automaticallyAdjustsContentInsets = false
        contentInsets = NSEdgeInsetsZero
    }
}

/// A view whose buttons can stick out a little and still be clicked on the part outside.
final class SpillBox: Box {
    override func hitTest(_ p: NSPoint) -> NSView? {
        if let v = super.hitTest(p) { return v }
        let q = convert(p, from: superview)
        for s in subviews.reversed() { if let v = s.hitTest(q) { return v } }
        return nil
    }
}

extension NSView {
    @discardableResult func add(_ views: NSView...) -> Self { views.forEach(addSubview); return self }
    func removeAll() { subviews.forEach { $0.removeFromSuperview() } }
}

/// A label and a pop-up choice on one line.
@MainActor
final class SelectRow: Box {
    private let name = Label(), shown = Label(), box = Pressable(), icon = IconView(.down, color: Color.muted)
    private let options: [(value: String, title: String)]
    private(set) var value: String?
    init(name: String, options: [(String, String)]) {
        self.options = options.map { ($0.0, $0.1) }
        super.init(frame: .zero)
        value = options.first?.0
        self.name.text = TextStyle.meta.string(name, color: Color.muted)
        box.background = Color.field; box.radius = Radius.m
        box.layer?.borderColor = Color.line.cgColor; box.layer?.borderWidth = 1
        box.label = name
        box.setAccessibilityRole(.popUpButton)
        box.add(shown, icon)
        add(self.name, box)
        draw()
        box.onPress = { [unowned self] in
            let menu = NSMenu()
            for (i, o) in self.options.enumerated() {
                let item = menu.addItem(withTitle: o.title, action: #selector(pick(_:)), keyEquivalent: "")
                item.target = self; item.tag = i
                item.state = o.value == value ? .on : .off
            }
            menu.popUp(positioning: nil, at: NSPoint(x: 0, y: box.bounds.height + 4), in: box)
        }
    }
    required init?(coder: NSCoder) { fatalError() }
    @objc private func pick(_ item: NSMenuItem) { value = options[item.tag].value; draw() }
    private func draw() {
        let title = options.first { $0.value == value }?.title ?? ""
        shown.text = TextStyle.control.string(title, color: Color.text, lineBreak: .byTruncatingTail)
        needsLayout = true
    }
    override func layout() {
        super.layout()
        let n = name.size()
        name.frame = NSRect(x: 0, y: (bounds.height - n.height) / 2, width: 52, height: n.height)
        box.frame = NSRect(x: 52, y: 0, width: bounds.width - 52, height: 40)
        let s = shown.size(width: box.bounds.width - 52)
        shown.frame = NSRect(x: 14, y: (40 - s.height) / 2, width: box.bounds.width - 52, height: s.height)
        icon.frame = NSRect(x: box.bounds.width - 12 - 18, y: 11, width: 18, height: 18)
    }
}
