// (dev) Clicks like a real mouse. Events go into the app's event queue, so they take the same path macOS uses to deliver them to a window.
// The real cursor doesn't move and other apps are not touched. Not part of the installed build.
import AppKit
#if !INSTALLED

/// The app object used in dev runs. It can pretend to be active without coming to the front. Only then does macOS make its window key and deliver clicks as usual.
final class TryApplication: NSApplication {
    nonisolated(unsafe) static var pretendActive = false
    override var isActive: Bool { TryApplication.pretendActive }
}

/// Random numbers that always come in the same order for a given seed.
struct Dice: RandomNumberGenerator {
    var state: UInt64
    mutating func next() -> UInt64 { state &+= 0x9e3779b97f4a7c15; var z = state; z = (z ^ (z >> 30)) &* 0xbf58476d1ce4e5b9; z = (z ^ (z >> 27)) &* 0x94d049bb133111eb; return z ^ (z >> 31) }
}

@MainActor
final class Hand {
    let delegate: Delegate
    var app: App { delegate.app }
    var root: RootView { delegate.root }
    var dice: Dice
    private var fired: [String] = []
    private var opened: [String] = []
    private var times: [Double] = []
    private var churning: [Task<Void, Never>] = []
    private(set) var redraws = 0

    init(_ delegate: Delegate, seed: UInt64) {
        self.delegate = delegate; dice = Dice(state: seed)
        Pressable.fired = { [unowned self] p in fired.append(Hand.name(p)) }
        let open = app.side.list.onOpen
        app.side.list.onOpen = { [unowned self] row in opened.append(row.id); open?(row) }
        app.openURL = { [unowned self] _ in times.append(0) }
    }

    /// Makes the window key, or puts it behind as if another app were in use.
    func front(_ yes: Bool) {
        TryApplication.pretendActive = yes
        // macOS may start the app hidden, and a hidden window can't become key. Its window is transparent, so nothing shows
        if NSApp.isHidden { NSApp.unhideWithoutActivation() }
        if yes { delegate.window.makeKey() } else { delegate.window.resignKey() }
        if delegate.window.isKeyWindow != yes { print("창의 상태를 바꾸지 못했어요") }
    }

    static func name(_ p: Pressable) -> String { (p as? ItemRow)?.row.id ?? p.label }
    func random(_ a: Double, _ b: Double) -> Double { a >= b ? a : Double.random(in: a...b, using: &dice) }
    static func rest(_ ms: Double) async { try? await Task.sleep(nanoseconds: UInt64(max(0, ms) * 1e6)) }
    func until(_ ms: Double, _ done: () -> Bool) async -> Bool { let end = CACurrentMediaTime() + ms / 1000; while CACurrentMediaTime() < end { if done() { return true }; await Hand.rest(4) }; return done() }

    func post(_ type: NSEvent.EventType, _ p: NSPoint, clicks: Int = 1) {
        guard let e = NSEvent.mouseEvent(with: type, location: p, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: delegate.window.windowNumber,
                                         context: nil, eventNumber: 0, clickCount: clicks, pressure: type == .leftMouseUp ? 0 : 1) else { return }
        NSApp.postEvent(e, atStart: false)
    }
    /// Presses, waits for `hold`, and releases. The hand slips by `slip` to the side and `down` toward the next row.
    func click(_ p: NSPoint, hold: Double, slip: CGFloat = 0, down: CGFloat = 0) async {
        post(.leftMouseDown, p); await Hand.rest(hold)
        let q = NSPoint(x: p.x + slip, y: p.y - down)
        if slip != 0 || down != 0 { post(.leftMouseDragged, q) }
        post(.leftMouseUp, q)
    }

    /// Everything that can be pressed and is not hidden.
    func pressables(_ v: NSView? = nil) -> [Pressable] {
        let v = v ?? root
        if v.isHidden { return [] }
        if let p = v as? Pressable { return [p] }
        return v.subviews.flatMap { pressables($0) }
    }
    func find(_ name: String) -> Pressable? { pressables().last { Hand.name($0) == name && $0.isEnabled } }
    /// A random point inside the view. For a row partly scrolled out of sight, only the visible part counts.
    func spot(_ v: NSView) -> NSPoint? {
        var r = v.convert(v.bounds, to: nil)
        if let clip = v.enclosingScrollView?.contentView { r = r.intersection(clip.convert(clip.bounds, to: nil)) }
        // macOS takes the bottom edge and corners of the window for resizing (confirmed with "clicks edge")
        if edges { r = r.intersection(root.bounds.insetBy(dx: 10, dy: 10)) }
        r = r.insetBy(dx: min(3, r.width / 3), dy: min(3, r.height / 3))
        guard r.width > 2, r.height > 2 else { return nil }
        return NSPoint(x: random(r.minX, r.maxX), y: random(r.minY, r.maxY))
    }

    /// Clicks the thing called `name` once.
    func tap(_ name: String) async {
        front(true)
        root.layoutSubtreeIfNeeded()
        guard let v = find(name), let p = spot(v) else { print("누를 것이 없어요: \(name)"); return }
        await click(p, hold: 40)
    }

    /// Whether to keep clicks away from the window's edges.
    var edges = true
    /// Clicks each spot along the window's bottom left edge three times, and counts how many reach a row.
    func edge() async -> String {
        var out: [String] = []
        for y in [1, 2, 3, 4, 5, 6, 8, 10, 14] {
            var line: [String] = []
            for x in [12, 14, 18, 24, 40, 140] {
                var n = 0
                for _ in 0..<3 {
                    fired = []
                    await click(NSPoint(x: x, y: y), hold: 15)
                    if await until(80, { !fired.isEmpty }) { n += 1 }
                }
                line.append("x\(x):\(n)")
            }
            out.append("  y\(y)  " + line.joined(separator: " "))
        }
        return "창 끝에서 세 번 가운데 줄에 닿은 수\n" + out.joined(separator: "\n")
    }

    // ── Changing the screen during clicks ──
    /// Does `what` every `every` milliseconds on average. Several, separated by commas, run together.
    func churn(_ what: String, every: Double) {
        for one in what.split(separator: ",").map(String.init) where one != "none" {
            churning.append(Task { @MainActor [unowned self] in
                var n = 0.0
                while !Task.isCancelled {
                    await Hand.rest(random(every * 0.3, every * 1.7)); n += 1; redraws += 1
                    switch one {
                    case "library": Shell.shared.onNews?("library.changed", nil)
                    case "jobs": await app.loadJobs()
                    case "lists": app.drawLists()
                    case "note": if let j = app.jobs.first { Shell.shared.onNews?("job.changed", ["videoId": j.videoId, "title": j.title, "channel": j.channel, "duration": j.duration, "state": j.state, "order": j.order, "progress": Double(Int(n) % 100) / 100, "redo": j.redo]) }
                    case "setup": Shell.shared.onNews?("setup.changed", ["ready": false, "target": "TinyASR", "state": "downloading", "size": 1_100_000_000, "got": n * 1e6, "library": app.setup?.library ?? "", "models": [["name": "TinyASR", "size": 1_100_000_000]]])
                    case "stopped": Shell.shared.onNews?("setup.changed", ["ready": false, "state": "stopped", "size": 1_100_000_000, "got": n * 1e6, "library": app.setup?.library ?? "", "models": [Obj]()])
                    case "top": app.drawTop()
                    case "main": app.drawMain()
                    default: break
                    }
                }
            })
        }
    }
    func calm() { churning.forEach { $0.cancel() }; churning = [] }

    // ── Clicking list rows ──
    /// Clicks `n` times and reports how many clicks were made and how many got a reaction. Rests for `gap` between clicks.
    func list(_ n: Int, hold: (Double, Double), gap: (Double, Double), kind: String = "l:", slide: (Double, Double) = (0, 0)) async -> String {
        var pressed = 0, reacted = 0, late = 0, right = 0, run = 0, longest = 0, waits: [Double] = [], lost: [String: Int] = [:]
        redraws = 0
        for _ in 0..<n {
            // Clicking the one already open changes nothing, so pick another row
            let rows = pressables(app.side.list).filter { Hand.name($0).hasPrefix(kind) && Hand.name($0) != key && spot($0) != nil }
            guard let row = rows.randomElement(using: &dice), let p = spot(row) else { await Hand.rest(20); continue }
            let id = Hand.name(row), before = opened.count, hit = root.hitTest(p).map { String(describing: type(of: $0)) } ?? "없음"
            pressed += 1
            let begin = CACurrentMediaTime(), h = random(hold.0, hold.1), home = row.convert(row.bounds, to: nil), drawn = redraws
            await click(p, hold: h, slip: 0, down: random(slide.0, slide.1))
            // A click that macOS delivers late because it is busy is not lost. Wait up to 3 seconds and count it separately
            func came() -> Bool { opened.count > before && opened[before...].contains(id) }
            var ok = await until(60, came)
            if !ok { ok = await until(3000, came); if ok { late += 1 } }
            if ok { reacted += 1; run = 0 } else { run += 1; longest = max(longest, run); lost[hit, default: 0] += 1
                let now = pressables(app.side.list).first { Hand.name($0) == id }
                print("사라짐: \(id) 누른 자리 \(p) 누를 때의 줄 \(home) 지금의 줄 \(now.map { "\($0.convert($0.bounds, to: nil))" } ?? "없음") 같은 줄 \(now === row) 대신 열린 것 \(opened[before...]) 지금 그 자리 \(root.hitTest(p).map { ($0 as? Pressable).map(Hand.name) ?? "\(type(of: $0))" } ?? "없음") 누른 동안 바뀜 \(redraws - drawn) 누른 시간 \(Int(h))") }
            if await until(random(gap.0, gap.1), { key == id }) { right += 1; waits.append((CACurrentMediaTime() - begin) * 1000 - h) }
        }
        waits.sort()
        return "누름 \(pressed) · 반응 \(reacted) · 사라짐 \(pressed - reacted)\(late > 0 ? " · 60ms 넘게 걸린 것 \(late)" : "") (연달아 가장 많이 \(longest)) · 쉬는 동안 글까지 열림 \(right) · 열리는 데 가운데 값 \(waits.isEmpty ? -1 : Int(waits[waits.count / 2]))ms 가장 긴 것 \(Int(waits.last ?? -1))ms · 그동안 화면 바뀜 \(redraws)" + (lost.isEmpty ? "" : " · 사라진 누름을 받은 것 \(lost.sorted { $0.key < $1.key }.map { "\($0.key) \($0.value)" }.joined(separator: ", "))")
    }
    /// What is open in the main pane.
    var key: String? {
        switch app.open { case .script(let o)?: return "l:" + o.key; case .job(let o)?: return "j:" + o.key; case .check(let c)?: return "c:" + c.url; default: return nil }
    }

    /// Clicks the same row every `gap` until it opens, and counts the clicks it took.
    func again(_ rounds: Int, gap: Double) async -> String {
        var counts: [Int: Int] = [:]
        for _ in 0..<rounds {
            let rows = pressables(app.side.list).filter { Hand.name($0).hasPrefix("l:") && Hand.name($0) != key && spot($0) != nil }
            guard let row = rows.randomElement(using: &dice) else { continue }
            let id = Hand.name(row)
            var n = 0
            while key != id && n < 30 {
                guard let v = pressables(app.side.list).first(where: { Hand.name($0) == id }), let p = spot(v) else { break }
                n += 1; await click(p, hold: 40); _ = await until(gap - 40) { key == id }
            }
            counts[key == id ? n : 99, default: 0] += 1
            await Hand.rest(200)
        }
        return "열릴 때까지 누른 수(99는 서른 번에도 안 열림): " + counts.sorted { $0.key < $1.key }.map { "\($0.key)번 \($0.value)회" }.joined(separator: ", ")
    }

    // ── Clicking buttons ──
    /// Sets up the screen with `ready` and clicks the button called `name`, `n` times.
    func button(_ name: String, _ n: Int, hold: (Double, Double), ready: () async -> Void) async -> String {
        var pressed = 0, reacted = 0, missing = 0, moved = 0, covered: [String: Int] = [:]
        for _ in 0..<n {
            await ready()
            guard await until(2500, { find(name) != nil }) else { missing += 1; continue }
            // A sheet that just appeared may not be laid out yet
            root.layoutSubtreeIfNeeded()
            guard let b = find(name), let p = spot(b) else { missing += 1; continue }
            if let hit = root.hitTest(p), !hit.isDescendant(of: b) { covered["\(type(of: hit))", default: 0] += 1 }
            fired = []; pressed += 1
            await click(p, hold: random(hold.0, hold.1))
            if await until(60, { fired.contains(name) }) { reacted += 1 }
            // Count it separately if the button disappeared or moved during the click
            else if find(name).map({ !$0.convert($0.bounds, to: nil).contains(p) }) ?? true { moved += 1 }
        }
        return "\(name): 누름 \(pressed) · 반응 \(reacted) · 사라짐 \(pressed - reacted)\(moved > 0 ? " (그중 버튼이 그 자리에서 없어진 것 \(moved))" : "")\(missing > 0 ? " · 버튼이 안 보임 \(missing)" : "")\(covered.isEmpty ? "" : " · 그 자리를 덮은 것 \(covered.map { "\($0.key) \($0.value)" }.joined(separator: ", "))")"
    }

    // ── Steps ──
    func run(_ what: String, _ rest: String) async {
        var o: [String: String] = [:]
        for w in rest.split(separator: " ") { let kv = w.split(separator: "=", maxSplits: 1).map(String.init); if kv.count == 2 { o[kv[0]] = kv[1] } }
        func pair(_ k: String, _ d: (Double, Double)) -> (Double, Double) { guard let v = o[k]?.split(separator: "-").compactMap({ Double($0) }), let a = v.first else { return d }; return (a, v.last ?? a) }
        let n = Int(o["n"] ?? "") ?? 100, hold = pair("hold", (20, 200)), gap = pair("gap", (30, 200))
        front(o["key"] != "no")
        churn(o["churn"] ?? "none", every: Double(o["every"] ?? "") ?? 100)
        let head = "[\(what) \(rest)]"
        switch what {
        case "list": print(head, await list(n, hold: hold, gap: gap, kind: o["kind"] ?? "l:", slide: pair("slide", (0, 0))))
        case "fold": print(head, await folds(n))
        case "edge": print(head, await edge())
        case "again": print(head, await again(n, gap: gap.0))
        case "button":
            let name = (o["name"] ?? "").replacingOccurrences(of: "_", with: " ")
            print(head, await button(name, n, hold: hold) { [self] in await prepare(o["in"] ?? "") })
        default: print("모르는 할 일: \(what)")
        }
        calm()
        await Hand.rest(150)
    }

    /// Sets up the screen that has the button.
    private func prepare(_ scene: String) async {
        func closeAll() { while let s = root.sheets.last { s.onClose = nil; s.close() } }
        func script() async { if key?.hasPrefix("l:") != true, let s = app.library?.last { await app.openScript(s) } }
        switch scene {
        case "side": closeAll()
        case "unfold": closeAll(); app.foldSide(false)
        case "script": closeAll(); await script()
        case "down": closeAll(); await script(); app.main.scrollTop = 400; await Hand.rest(20)
        case "menu": closeAll(); await script(); if find("삭제") == nil { find("더 보기")?.onPress?() }
        case "settings": if root.sheets.isEmpty { app.openSettings() }
        case "stop": closeAll(); app.tryAskStop()
        case "redo": closeAll(); app.tryAskRedo()
        case "undo": closeAll(); app.tryUndo("휴지통으로 옮겼어요.")
        case "toast": closeAll(); app.toast("스크립트가 준비됐어요", "보기") {}
        case "known": closeAll(); if let s = app.library?.last { await app.tryKnown(s) }
        case "job": closeAll(); if let j = app.jobs.first, key != "j:" + j.videoId { app.tryOpenJob(j.videoId) }
        default: break
        }
    }

    /// Clicks paragraph times `n` times.
    func times(_ n: Int, churn what: String, every: Double, key isKey: Bool) async -> String {
        front(isKey)
        await prepare("script")
        churn(what, every: every)
        var pressed = 0, reacted = 0
        for _ in 0..<n {
            guard let text = (app.main.body as? ReadBody)?.text, let r = text.rect(of: Int(random(0, Double(min(6, text.paras.count - 1))))) else { await Hand.rest(20); continue }
            let p = text.convert(NSPoint(x: random(4, 30), y: r.minY + 12), to: nil)
            guard root.main.convert(root.main.bounds, to: nil).insetBy(dx: 0, dy: 90).contains(p) else { continue }
            let before = times.count
            pressed += 1
            await click(p, hold: random(20, 150))
            if await until(60, { times.count > before }) { reacted += 1 }
        }
        calm()
        return "누름 \(pressed) · 반응 \(reacted) · 사라짐 \(pressed - reacted)"
    }

    /// Clicks the fold button, then clicks it or something else again during the 0.2 s animation. Repeats `n` times.
    func folds(_ n: Int) async -> String {
        front(true)
        await prepare("script")
        var pressed = 0, reacted = 0, wrong = 0, kinds: [String: (Int, Int)] = [:], waits: [Double] = []
        func hit(_ name: String, _ done: () -> Bool) async {
            guard let v = find(name), let p = spot(v) else { return }
            fired = []; pressed += 1
            // Time from release until the app receives it, and the main thread's stalls in between
            var sent = 0.0, got = 0.0, last = CACurrentMediaTime(), stalls: [(Double, Double)] = []
            let drawn = redraws
            let ear = NSEvent.addLocalMonitorForEvents(matching: .leftMouseUp) { e in got = CACurrentMediaTime(); return e }
            let pulse = Task { @MainActor in while !Task.isCancelled { let now = CACurrentMediaTime(); if now - last > 0.012 { stalls.append((last, now - last)) }; last = now; await Hand.rest(2) } }
            defer { pulse.cancel(); if let ear { NSEvent.removeMonitor(ear) } }
            await click(p, hold: random(10, 60))
            sent = CACurrentMediaTime()
            var ok = await until(80, done)
            if !ok {
                // Tell a late click from one that is really lost
                let b = CACurrentMediaTime(), hitBy = root.hitTest(root.superview?.convert(p, from: nil) ?? p).map { ($0 as? Pressable).map(Hand.name) ?? "\(type(of: $0))" } ?? "없음"
                ok = await until(1000, done)
                print("  \(ok ? "늦음 +\(Int((CACurrentMediaTime() - b) * 1000))ms" : "사라짐"): \(name) 자리 \(Int(p.x)),\(Int(p.y)) 그 자리를 받는 것 \(hitBy) 불린 것 \(fired) 뗀 뒤 받기까지 \(Int((got - sent) * 1000))ms \(pressed)번째 누름, 그린 횟수 \(redraws - drawn), 화면 스레드가 멈춘 때(뗀 때부터)와 길이 " + stalls.map { "\(Int(($0.0 - sent) * 1000)):\(Int($0.1 * 1000))ms" }.joined(separator: " "))
            }
            waits.append((got - sent) * 1000)
            let kind = name.hasPrefix("l:") ? "목록의 글" : name
            if ok { reacted += 1 }
            kinds[kind, default: (0, 0)].0 += 1; if ok { kinds[kind]!.1 += 1 }
        }
        for _ in 0..<n {
            for _ in 0..<Int(random(1, 4.99)) {
                let was = root.folded
                await hit(was ? "목록 펴기" : "목록 접기") { root.folded != was }
                await Hand.rest(random(0, 180))
            }
            let rows = root.folded ? [] : pressables(app.side.list).map(Hand.name).filter { $0.hasPrefix("l:") && $0 != key }
            let name = random(0, 1) < 0.5 || rows.isEmpty ? "더 보기" : rows.randomElement(using: &dice)!
            await hit(name) { fired.contains(name) }
            await prepare("side")
            await Hand.rest(350)
            // Where things should be once the animation is over
            let x: CGFloat = root.folded ? 60 : 300, pad: CGFloat = root.folded ? 130 : 24
            let still = root.main.layer?.presentation()?.frame.minX ?? -1, bar = root.main.verticalScroller?.layer?.presentation()?.frame.minX, home = root.main.verticalScroller?.frame.minX
            if root.main.frame != NSRect(x: x, y: 0, width: 1080 - x, height: 680) || abs(still - x) > 0.5 || root.main.sidePad != pad || bar != home || root.side.contentHidden != root.folded || !root.main.clips { wrong += 1 }
        }
        waits.sort()
        return "누름 \(pressed) · 반응 \(reacted) · 사라짐 \(pressed - reacted) · 뗀 뒤 받기까지 가운데 \(Int(waits[waits.count / 2]))ms 가장 긴 것 \(waits.suffix(3).map { Int($0) }) · 끝난 자리가 어긋난 것 \(wrong)/\(n) · " + kinds.sorted { $0.key < $1.key }.map { "\($0.key) \($0.value.1)/\($0.value.0)" }.joined(separator: ", ")
    }

    /// Clicks the input fields `n` times and checks that the cursor lands in them.
    func fields(_ n: Int, churn what: String, every: Double, key isKey: Bool) async -> String {
        front(isKey)
        churn(what, every: every)
        var pressed = 0, reacted = 0
        for i in 0..<n {
            let f = i % 2 == 0 ? app.side.find : app.side.link
            delegate.window.makeFirstResponder(nil)
            guard f.isEnabled, let p = spot(f) else { continue }
            pressed += 1
            // While a text field is pressed, macOS holds on to the mouse
            await click(p, hold: random(20, 120))
            if await until(100, { f.input.currentEditor() != nil }) { reacted += 1 }
        }
        calm(); delegate.window.makeFirstResponder(nil)
        return "누름 \(pressed) · 반응 \(reacted) · 사라짐 \(pressed - reacted)"
    }

    /// Drags a waiting video to another place `n` times, and checks that it went where it was dropped.
    func drags(_ n: Int, churn what: String, every: Double, key isKey: Bool) async -> String {
        front(isKey)
        churn(what, every: every)
        var tried = 0, done = 0
        for _ in 0..<n {
            let ids = app.jobs.filter { $0.state == "waiting" }.map(\.videoId)
            guard ids.count > 2 else { await Hand.rest(50); continue }
            let from = Int(random(0, Double(ids.count) - 0.01)); var to = Int(random(0, Double(ids.count) - 0.01)); if to == from { to = (from + 1) % ids.count }
            app.side.list.scrollToTop(); await Hand.rest(20)
            func row(_ id: String) -> NSRect? { pressables(app.side.list).first { Hand.name($0) == "j:" + id }.map { $0.convert($0.bounds, to: nil) } }
            guard let a = row(ids[from]), let b = row(ids[to]) else { continue }
            tried += 1
            var want = ids; let id = want.remove(at: from); want.insert(id, at: to)
            // Drop on the lower half of the row when moving down, on the upper half when moving up. Window coordinates start at the bottom
            let start = NSPoint(x: a.midX, y: a.midY), end = NSPoint(x: b.midX, y: to > from ? b.minY + 6 : b.maxY - 6)
            post(.leftMouseDown, start); await Hand.rest(random(10, 60))
            for s in 1...6 { post(.leftMouseDragged, NSPoint(x: start.x, y: start.y + (end.y - start.y) * CGFloat(s) / 6)); await Hand.rest(random(5, 25)) }
            post(.leftMouseUp, end)
            if await until(400, { app.jobs.filter { $0.state == "waiting" }.map(\.videoId) == want }) { done += 1 }
        }
        calm()
        return "끌기 \(tried) · 옮겨짐 \(done) · 안 옮겨짐 \(tried - done)"
    }
}
#endif
