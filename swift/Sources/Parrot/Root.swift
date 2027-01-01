// The whole window: sidebar, main pane and what floats above them. Also handles folding and unfolding the sidebar.
import AppKit

/// The top area used to drag the window. A double-click zooms it.
final class DragStrip: NSView {
    override func mouseDown(with e: NSEvent) { if e.clickCount == 2 { window?.performZoom(nil) } else { window?.performDrag(with: e) } }
    override var mouseDownCanMoveWindow: Bool { false }
}

/// Only the views placed on it take clicks. Clicks on empty space pass through.
final class Overlay: Box {
    override func hitTest(_ p: NSPoint) -> NSView? { let v = super.hitTest(p); return v === self ? nil : v }
}

@MainActor
final class RootView: Box {
    let side = SideView(), main = MainView(), overlay = Overlay()
    private let line = Box(background: Color.line)
    // Two white backgrounds. On Macs with glass the window is transparent, so anything unpainted shows what is behind the window.
    // The main pane slides in from its old position when folding or unfolding, so the area it crosses needs a background too.
    /// The area that always belongs to the main pane (from 300 to the right edge).
    private let mainPaper = Box(background: Color.paper)
    /// The sidebar area (0 to 300) when folded. Hidden when unfolded so that the glass and gray show.
    private let foldPaper = Box(background: Color.paper)
    private let foldButton = IconButton(.side, label: L("Hide sidebar"), color: Color.onControl)
    private let mark = Label()
    private let top = DragStrip(), corner = DragStrip()
    private(set) var folded = false
    private var toast: ToastView?
    private var glassView: NSView?
    var onFold: () -> Void = {}
    private var hoverFold = false, slides = 0
    private var foldArea: NSTrackingArea?

    init() {
        super.init(frame: NSRect(x: 0, y: 0, width: 1080, height: 680))
        // The main pane is above the sidebar. When unfolding, the sidebar appears only where the main pane has moved away,
        // so it never overlaps the passing text.
        add(foldPaper, mainPaper, side, mark, foldButton, main, line, top, corner, overlay)
        foldPaper.alphaValue = 0
        // When folded, only the first letter of the name stays, and it becomes the unfold button.
        mark.text = SideView.logo(size: 20, text: "P")
        mark.alphaValue = 0
        mark.setAccessibilityElement(false)
        foldButton.onPress = { [unowned self] in onFold() }
        foldButton.tip = true
    }
    required init?(coder: NSCoder) { fatalError() }

    /// Puts macOS glass behind the sidebar. Macs without it keep the plain light gray.
    func installGlass() {
        guard #available(macOS 26.0, *) else { return }
        let glass = NSGlassEffectView(frame: .zero)
        glass.cornerRadius = 0
        addSubview(glass, positioned: .below, relativeTo: foldPaper)
        glassView = glass
        side.glass = true
        window?.isOpaque = false
        window?.backgroundColor = .clear
    }

    var sheets: [Sheet] { overlay.subviews.compactMap { $0 as? Sheet } }

    /// Opens a dialog. Esc or a click outside closes it.
    func sheet(_ label: String) -> Sheet {
        let s = Sheet(label: label)
        s.frame = overlay.bounds
        s.autoresizingMask = [.width, .height]
        overlay.addSubview(s)
        window?.makeFirstResponder(s)
        return s
    }

    var hasToast: Bool { toast?.superview != nil }
    #if !INSTALLED
    var tryToast: String { toast?.superview == nil ? "없음" : "\(toast!.said) [버튼 \(toast!.button?.label ?? "없음")]" }
    #endif

    func showToast(_ new: ToastView?) {
        toast?.removeFromSuperview()
        toast = new
        if let new { overlay.addSubview(new, positioned: .below, relativeTo: sheets.first); needsLayout = true }
    }

    private var sideWidth: CGFloat { folded ? Metric.railWidth : Metric.sideWidth }

    func fold(_ yes: Bool, animated: Bool) {
        // The position and padding visible now. The slide starts here, so folding or unfolding again midway continues from what is on screen.
        let wasAt = main.layer?.presentation()?.frame.minX ?? main.frame.minX
        let wasPad = main.sidePad + ((main.page.layer?.presentation()?.frame.minX ?? main.page.frame.minX) - main.page.frame.minX)
        folded = yes
        side.folded = yes
        main.folded = yes
        foldButton.label = yes ? L("Show sidebar") : L("Hide sidebar")
        foldButton.toolTip = "\(foldButton.label) (⌃⌘S)"
        foldButton.setAccessibilityExpanded(!yes)
        foldButton.showsHover = !yes
        // Set the frame directly. If macOS animates it (allowsImplicitAnimation), it moves the scroll view step by step,
        // and those steps do not run while the window is covered, which leaves the main pane at its old position.
        layoutNow()
        foldButton.checkHover()
        main.layoutSubtreeIfNeeded()
        // When folding, the sidebar area turns white at once.
        foldPaper.alphaValue = yes ? 1 : 0
        let time = animated ? 0.2 : 0
        // Animate only what is seen. The main pane slides from its old position, and the text moves from its old padding to the new one.
        main.slide(from: wasAt - main.frame.minX, over: time)
        line.slide(from: wasAt - main.frame.minX, over: time)
        // The scroll bar stays at the right edge of the window. If it slid with the pane, it would pass over the text and buttons.
        main.verticalScroller?.slide(from: main.frame.minX - wasAt, over: time)
        main.page.slide(from: wasPad - main.sidePad, over: time)
        // When unfolding, the text starts further right than the new width of the main pane. Do not clip it during the slide.
        slides += 1
        let mine = slides
        main.clips = time == 0
        if time > 0 { DispatchQueue.main.asyncAfter(deadline: .now() + time + 0.05) { [weak self] in if let self, self.slides == mine { self.main.clips = true } } }
        line.fade(to: yes ? 0 : 1, over: time)
        mark.fade(to: yes && !hoverFold ? 1 : 0, over: animated ? 0.15 : 0)
        foldButton.image.fade(to: yes && !hoverFold ? 0 : 1, over: animated ? 0.15 : 0)
    }

    override func layout() { super.layout(); layoutNow() }

    private func layoutNow() {
        let w = sideWidth
        side.frame = NSRect(x: 0, y: 0, width: w, height: bounds.height)
        glassView?.frame = NSRect(x: 0, y: 0, width: Metric.sideWidth, height: bounds.height)
        foldPaper.frame = NSRect(x: 0, y: 0, width: Metric.sideWidth, height: bounds.height)
        mainPaper.frame = NSRect(x: Metric.sideWidth, y: 0, width: max(0, bounds.width - Metric.sideWidth), height: bounds.height)
        glassView?.isHidden = folded
        main.frame = NSRect(x: w, y: 0, width: bounds.width - w, height: bounds.height)
        line.frame = NSRect(x: w - 1, y: 0, width: 1, height: bounds.height)
        top.frame = NSRect(x: 0, y: 0, width: bounds.width, height: 18)
        corner.frame = NSRect(x: 0, y: 0, width: Metric.sideWidth, height: 38)
        overlay.frame = bounds
        // Next to settings when unfolded, below the window's traffic lights when folded.
        foldButton.frame.origin = folded ? NSPoint(x: 8, y: 40) : side.foldSlot
        let m = mark.size()
        mark.frame = NSRect(x: 16, y: 40 + (32 - m.height) / 2, width: m.width + 2, height: m.height)
        if let toast {
            let left = w, area = bounds.width - left
            toast.fit(max: area - 48)
            toast.frame.origin = NSPoint(x: (left + (area - toast.frame.width) / 2).rounded(), y: bounds.height - 24 - toast.frame.height)
        }
    }

    // When folded, hovering over "P." turns it into the unfold icon.
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let foldArea { removeTrackingArea(foldArea) }
        foldArea = NSTrackingArea(rect: NSRect(x: 8, y: 40, width: 32, height: 32), options: [.mouseEnteredAndExited, .activeInKeyWindow], owner: self)
        addTrackingArea(foldArea!)
    }
    override func mouseEntered(with e: NSEvent) { hoverFold = true; showMark() }
    override func mouseExited(with e: NSEvent) { hoverFold = false; showMark() }
    private func showMark() {
        guard folded else { return }
        mark.fade(to: hoverFold ? 0 : 1, over: 0.15)
        foldButton.image.fade(to: hoverFold ? 1 : 0, over: 0.15)
    }
}
