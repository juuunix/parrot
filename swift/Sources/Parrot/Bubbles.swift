// A wave of dots. Pale dots ripple in place of the thumbnail while a video is being fetched.
// The thumbnail fades in blurred below them and sharpens as the download progresses.
import AppKit
import CoreImage

/// Calls back on every screen refresh.
///
/// macOS stops calling when the window is covered or the display is off, which would leave an animation stuck halfway.
/// So if no call comes for a while, a timer takes over and the animation still finishes. Checks without a window (dev-only `--try`) use only the timer.
@MainActor
final class Ticker: NSObject {
    #if INSTALLED
    static let offscreen = false
    #else
    static var offscreen = false
    #endif
    private var link: CADisplayLink?, timer: Timer?
    private let act: (CFTimeInterval) -> Void
    private var last = CACurrentMediaTime()

    init(_ view: NSView, _ act: @escaping (CFTimeInterval) -> Void) {
        self.act = act
        super.init()
        if !Ticker.offscreen {
            let l = view.displayLink(target: self, selector: #selector(step(_:)))
            l.add(to: .main, forMode: .common)
            link = l
        }
        timer = Timer.scheduledTimer(withTimeInterval: Ticker.offscreen ? 1.0 / 60 : 0.1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                let now = CACurrentMediaTime()
                // Stay out of the way while macOS is calling on time.
                if Ticker.offscreen || now - self.last > 0.15 { self.last = now; self.act(now) }
            }
        }
        if let timer { RunLoop.main.add(timer, forMode: .common) }
    }
    @objc private func step(_ l: CADisplayLink) { last = CACurrentMediaTime(); act(l.targetTimestamp) }
    func stop() { link?.invalidate(); timer?.invalidate(); link = nil; timer = nil }
}

extension NSView {
    /// Changes the opacity. The value is set at once and only the visible part fades.
    /// With `animator()`, the value could stay halfway while the window is covered.
    func fade(to alpha: CGFloat, over seconds: Double) {
        wantsLayer = true
        let from = layer?.presentation()?.opacity ?? Float(alphaValue)
        alphaValue = alpha
        layer?.removeAnimation(forKey: "fade")
        guard seconds > 0, !Motion.still, !Ticker.offscreen, from != Float(alpha) else { return }
        let a = CABasicAnimation(keyPath: "opacity")
        a.fromValue = from; a.toValue = Float(alpha); a.duration = seconds
        a.timingFunction = CAMediaTimingFunction(name: .default)
        layer?.add(a, forKey: "fade")
    }

    /// Fades in when first shown.
    func appear() {
        guard !Motion.still else { return }
        wantsLayer = true
        let a = CABasicAnimation(keyPath: "opacity")
        a.fromValue = 0; a.toValue = 1; a.duration = 0.5
        a.timingFunction = CAMediaTimingFunction(name: .easeOut)
        layer?.add(a, forKey: "appear")
    }

    /// Slides into place from `dx` to the side. The frame is already final, and only the visible part moves.
    func slide(from dx: CGFloat, over seconds: Double) {
        wantsLayer = true
        layer?.removeAnimation(forKey: "slide")
        guard seconds > 0, dx != 0, !Motion.still, !Ticker.offscreen else { return }
        let a = CABasicAnimation(keyPath: "transform.translation.x")
        a.fromValue = dx; a.toValue = 0; a.duration = seconds
        a.timingFunction = CAMediaTimingFunction(name: .default)
        layer?.add(a, forKey: "slide")
    }
}

enum Motion {
    /// The "Reduce motion" setting in macOS.
    static var still: Bool { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }
    static func ease(_ x: CGFloat) -> CGFloat { let x = max(0, min(1, x)); return x * x * (3 - 2 * x) }
}

@MainActor
final class Bubbles: NSView {
    nonisolated static let wide: CGFloat = 560, high: CGFloat = 350
    private(set) var id: String?
    private var goal: CGFloat = 0, rest: CGFloat = 0
    // `shown` is how much is downloaded, `seen` how far the thumbnail has appeared, `calm` how far the wave has settled. All three follow smoothly.
    private var shown: CGFloat = 0, seen: CGFloat = 0, calm: CGFloat = 0, born: CGFloat = 0
    private var picture: CIImage?
    private var drawnBlur: CGFloat = -1
    private var last: CFTimeInterval = 0
    private var link: Ticker?
    private var again: Timer?
    private let image = CALayer(), dots = DotsLayer()
    private static let context = CIContext(options: [.cacheIntermediates: false])
    /// Tells where the thumbnail image is.
    static var thumbURL: (String) -> URL? = { _ in nil }

    init() {
        super.init(frame: NSRect(x: 0, y: 0, width: 280, height: 175))
        wantsLayer = true
        layer?.backgroundColor = NSColor(hex: 0xf4f8ff).cgColor
        layer?.cornerRadius = Radius.l
        layer?.masksToBounds = true
        image.contentsGravity = .resizeAspectFill
        image.opacity = 0
        dots.contentsScale = 2
        dots.opacity = 0
        layer?.addSublayer(image)
        layer?.addSublayer(dots)
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError() }

    override var isFlipped: Bool { true }

    override func layout() {
        super.layout()
        CATransaction.begin(); CATransaction.setDisableActions(true)
        dots.frame = bounds
        // Enlarge it a little so that the blurred edges stay out of view.
        image.frame = bounds.insetBy(dx: -bounds.width * 0.035, dy: -bounds.height * 0.035)
        CATransaction.commit()
    }

    override func viewDidMoveToWindow() { super.viewDidMoveToWindow(); if window != nil { load(); run() } else { stop() } }

    /// The thumbnail is downloaded after the video is added. If it is missing, keep trying until it arrives.
    func load() {
        guard let id, picture == nil, again == nil else { return }
        if let url = Bubbles.thumbURL(id), let found = CIImage(contentsOf: url) { picture = found; drawnBlur = -1; run(); return }
        again = Timer.scheduledTimer(withTimeInterval: 0.4, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.again = nil; if self?.window != nil { self?.load() } }
        }
    }

    func show(_ id: String?, goal: CGFloat, rest: CGFloat = 0) {
        if let id, id != self.id { self.id = id; picture = nil; seen = 0; load() }
        self.goal = goal; self.rest = rest
        run()
    }

    private func run() {
        guard link == nil, window != nil else { return }
        link = Ticker(self) { [weak self] now in self?.step(now) }
    }

    private func stop() { link?.stop(); link = nil; last = 0 }

    private func step(_ now: CFTimeInterval) {
        let past = last > 0 ? min(0.1, now - last) * 1000 : 0, k = 1 - exp(-past / 380)
        last = now
        func near(_ now: CGFloat, _ to: CGFloat) -> CGFloat { abs(to - now) < 0.004 ? to : now + (to - now) * k }
        shown = near(shown, goal); calm = near(calm, rest)
        born = min(1, born + past / 900)
        if picture != nil { seen = min(1, seen + past / 1100) }
        draw(Motion.still ? 0 : now)
        // Stop drawing once the wave has settled.
        if seen == 1 && shown == goal && calm == 1 && rest == 1 { stop() }
    }

    private func draw(_ t: CFTimeInterval) {
        CATransaction.begin(); CATransaction.setDisableActions(true)
        let seen = Motion.ease(self.seen)
        dots.opacity = Float(Motion.ease(born))
        image.opacity = Float(seen)
        // Sharpen with the download. Redraw only when it changed enough to see.
        let blur = shown < 1 ? (1 - shown) * 12 : 0
        if let picture, abs(blur - drawnBlur) > 0.15 || (blur == 0 && drawnBlur != 0) {
            drawnBlur = blur
            let per = picture.extent.height / (175 * 1.07)
            let out = blur > 0 ? picture.clampedToExtent().applyingGaussianBlur(sigma: Double(blur * per)).cropped(to: picture.extent) : picture
            image.contents = Bubbles.context.createCGImage(out, from: picture.extent)
        }
        dots.seen = seen
        // The dots fade out as the thumbnail sharpens. Without a thumbnail, they keep rippling.
        dots.strength = 1 - seen * (1 - (1 - Motion.ease(shown * 2)) * (1 - calm))
        dots.time = CGFloat(t)
        dots.setNeedsDisplay()
        CATransaction.commit()
    }
}

private final class DotsLayer: CALayer {
    var seen: CGFloat = 0, strength: CGFloat = 1, time: CGFloat = 0
    private static let pale = NSColor(hex: 0xd9e8ff).cgColor, blue = NSColor(hex: 0xb9d5ff).cgColor, warm = NSColor(hex: 0xffe9b3).cgColor, back = NSColor(hex: 0xf4f8ff).cgColor

    override func draw(in g: CGContext) {
        let wide = Bubbles.wide, high = Bubbles.high, t = time
        g.scaleBy(x: bounds.width / wide, y: bounds.height / high)
        g.setAlpha(1 - seen)
        g.setFillColor(DotsLayer.back)
        g.fill(CGRect(x: 0, y: 0, width: wide, height: high))
        g.setAlpha(strength)
        var y: CGFloat = 15
        while y < high {
            var x: CGFloat = 10
            while x < wide {
                let far = hypot(x - wide / 2, y - high / 2) / 60
                let wave = 0.5 + 0.5 * sin(far * 1.5 - t * 4.6 + sin(x / 90 + t) * 0.8), hue = 0.5 + 0.5 * sin(far * 0.75 - t * 2.3)
                g.setFillColor(hue > 0.8 ? DotsLayer.warm : wave > 0.5 ? DotsLayer.blue : DotsLayer.pale)
                let r = 1.8 + 7 * wave * wave
                g.fillEllipse(in: CGRect(x: x - r, y: y - r, width: r * 2, height: r * 2))
                x += 20
            }
            y += 20
        }
    }
}
