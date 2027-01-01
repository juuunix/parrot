// (dev) Runs steps in an invisible window and saves the screen as an image. Not part of the installed build.
// Never touches the real clipboard, browser or Finder; it only prints what would have been done.
import AppKit
#if !INSTALLED

@MainActor
struct Try {
    let delegate: Delegate
    /// Another window that stands in for one opened by macOS. Never shown.
    static let other = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 50, height: 50), styleMask: .titled, backing: .buffered, defer: false)
    var app: App { delegate.app }

    func run(_ steps: [String]) async {
        var hand: Hand?
        for step in steps {
            let parts = step.split(separator: " ", maxSplits: 1).map(String.init)
            guard let what = parts.first, !what.hasPrefix("#") else { continue }
            let rest = parts.count > 1 ? parts[1] : ""
            switch what {
            case "wait": try? await Task.sleep(nanoseconds: UInt64((Double(rest) ?? 0) * 1e6))
            case "ready": await until { app.library != nil && app.setup != nil }
            case "open":
                if rest == "long", let s = app.library?.max(by: { $0.seconds < $1.seconds }) { await app.openScript(s) }
                else if let s = app.library?[safe: Int(rest) ?? 0] { await app.openScript(s) }
            case "find": app.side.find.value = rest; app.search()
            case "link": app.side.link.value = rest; app.check()
            case "ask": app.side.link.value = rest; app.check(asks: true)
            case "settings": app.openSettings()
            case "fold": app.foldSide(rest != "no")
            case "scroll": app.main.scrollTop = app.main.page.frame.height * CGFloat(Double(rest) ?? 0)
            case "news": if let j = fromJSON(rest) as? [Any], let name = j.first as? String { Shell.shared.onNews?(name, j.count > 1 ? j[1] : nil) }
            case "copy": delegate.tryCopy(rest, first: false)
            case "front": delegate.tryFront(rest == "yes")
            case "pick": delegate.tryPick(rest)
            case "press":
                // Press the button with this name
                if let b = find(delegate.root, named: rest) { b.onPress?() } else { print("없는 버튼: \(rest)") }
            // Pretend the mouse is over the button with this name
            case "hover":
                if let b = find(delegate.root, named: rest), let e = NSEvent.enterExitEvent(with: .mouseEntered, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil, eventNumber: 0, trackingNumber: 0, userData: nil) { b.mouseEntered(with: e) } else { print("없는 버튼: \(rest)") }
            case "id": app.openId(rest)
            case "job": app.tryOpenJob(rest)
            case "undo": app.tryUndo(rest)
            case "paras": if let list = fromJSON(rest) as? [Any] { app.tryWrite(Para.list(["paragraphs": list])) }
            case "raw":
                do { print(String(describing: try await Shell.shared.ask(rest)).prefix(300)) } catch { print("실패", error) }
            case "key":
                // A synthetic key press, written as "53", "48" or "3 cmd"
                let w = rest.split(separator: " ").map(String.init)
                var flags: NSEvent.ModifierFlags = []
                if w.contains("cmd") { flags.insert(.command) }; if w.contains("ctrl") { flags.insert(.control) }; if w.contains("shift") { flags.insert(.shift) }
                if let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: w.contains("other") ? Try.other.windowNumber : delegate.window.windowNumber,
                                            context: nil, characters: w.first == "36" ? "\r" : "", charactersIgnoringModifiers: w.first == "36" ? "\r" : "", isARepeat: false, keyCode: UInt16(w.first ?? "") ?? 0) { NSApp.sendEvent(e) }
            // Move a waiting video several times in a row without a pause, as ⌥↑↓ would: "nudge <video> -1 3"
            case "nudge":
                let w = rest.split(separator: " ").map(String.init)
                func order() -> String { app.jobs.filter { $0.state == "waiting" }.map { String($0.videoId.suffix(2)) }.joined(separator: " ") }
                let before = order()
                for _ in 0..<(Int(w.last ?? "") ?? 1) { app.side.list.onNudge?(w.first ?? "", Int(w[safe: 1] ?? "") ?? 1) }
                try? await Task.sleep(nanoseconds: 800_000_000)
                print("기다리는 순서 \(before) → \(order())")
            case "name": if let f = (app.main.body as? ReadBody)?.editor { print("이름 칸: \((f.currentEditor()?.string ?? f.stringValue).prefix(40))"); if rest != "" { f.currentEditor()?.string = rest } } else { print("이름 칸이 없어요") }
            // Turn animation on or off. When on, it takes the same path as in a real window
            case "motion": Ticker.offscreen = rest != "on"
            // Draw the screen in mid-animation over pink, and print where across the width it is left unpainted (pink)
            case "pink": print(uncovered())
            case "measure": await measure()
            // Click with real mouse events: "clicks list n=1000 churn=library every=100 hold=20-200 gap=30-200 key=no" (see TryClicks.swift)
            case "clicks", "times", "fields", "drags":
                if hand == nil { hand = Hand(delegate, seed: 7) }
                let w = rest.split(separator: " ", maxSplits: 1).map(String.init)
                if what == "clicks" { await hand!.run(w.first ?? "", w.count > 1 ? w[1] : ""); continue }
                func value(_ k: String) -> String? { rest.split(separator: " ").first { $0.hasPrefix(k + "=") }.map { String($0.dropFirst(k.count + 1)) } }
                let n = Int(value("n") ?? "") ?? 100, churn = value("churn") ?? "none", every = Double(value("every") ?? "") ?? 100, key = value("key") != "no"
                print("[\(step)]", what == "times" ? await hand!.times(n, churn: churn, every: every, key: key) : what == "fields" ? await hand!.fields(n, churn: churn, every: every, key: key) : await hand!.drags(n, churn: churn, every: every, key: key))
            // Time to open a long transcript, the longest stall after that, estimated and exact height, and whether going to a found paragraph lands and stays in the right place
            case "long": await long()
            // Save an image in mid-unfold, to see whether the right edge of the text is cut off
            case "layers": moving(rest)
            case "unfold":
                app.foldSide(true); try? await Task.sleep(nanoseconds: 500_000_000); app.foldSide(false)
                try? await Task.sleep(nanoseconds: UInt64((Double(rest.split(separator: " ").first ?? "") ?? 60) * 1e6)); moving(String(rest.split(separator: " ").last ?? ""))
            // Tamper with a listed transcript's file as if from outside: "file lock 2" removes permissions; also unlock, break (corrupts it), empty and remove
            case "file":
                let w = rest.split(separator: " ").map(String.init), fm = FileManager.default
                guard let s = app.library?[safe: Int(w.last ?? "") ?? 0] else { print("없는 글"); continue }
                switch w[0] {
                case "lock": try? fm.setAttributes([.posixPermissions: 0], ofItemAtPath: s.path)
                case "unlock": try? fm.setAttributes([.posixPermissions: 0o644], ofItemAtPath: s.path)
                case "break": try? Data([0xff, 0xfe, 0, 0x81]).write(to: URL(fileURLWithPath: s.path))
                case "empty": try? Data().write(to: URL(fileURLWithPath: s.path))
                default: try? fm.removeItem(atPath: s.path)
                }
            // Watch the current toast and the open transcript for `rest` milliseconds, and print only changes
            case "watch":
                let b = CACurrentMediaTime(); var last = ""
                while CACurrentMediaTime() - b < (Double(rest) ?? 0) / 1000 {
                    var now = "안내: \(delegate.root.tryToast) · 열린 글: "
                    if case .script(let o)? = app.open { now += o.script.info.title.prefix(12) } else { now += "없음" }
                    if now != last { print(String(format: "  %4.1f초 ", CACurrentMediaTime() - b) + now); last = now }
                    try? await Task.sleep(nanoseconds: 100_000_000)
                }
            // Click a list row like a real mouse
            case "tap":
                if hand == nil { hand = Hand(delegate, seed: 7) }
                if let s = app.library?[safe: Int(rest) ?? 0] { await hand!.tap("l:" + s.key) }
            // Capture the screen at the given milliseconds while unfolding (open) or folding (close): "frames open /path/name 30 60 90"
            case "frames":
                let w = rest.split(separator: " ").map(String.init)
                app.foldSide(w[0] == "open"); try? await Task.sleep(nanoseconds: 500_000_000)
                app.foldSide(w[0] != "open")
                let b = CACurrentMediaTime()
                for ms in w.dropFirst(2).compactMap(Double.init) {
                    try? await Task.sleep(nanoseconds: UInt64(max(0, ms - (CACurrentMediaTime() - b) * 1000) * 1e6))
                    print("\(w[0]) \(Int((CACurrentMediaTime() - b) * 1000))ms:", terminator: " "); moving("\(w[1])-\(Int(ms)).png")
                }
                try? await Task.sleep(nanoseconds: 300_000_000)
            // Click the button with this name like a real mouse, once it is there
            case "click":
                if hand == nil { hand = Hand(delegate, seed: 7) }
                if await hand!.until(20_000, { hand!.find(rest) != nil }) { await hand!.tap(rest) } else { print("실패: 누를 것이 안 나타남: \(rest)") }
            // Wait up to so many seconds for a text to show up ("see 30 text") or go away ("gone 30 text"), and say whether it did
            case "see", "gone":
                let w = rest.split(separator: " ", maxSplits: 1).map(String.init), b = CACurrentMediaTime(), end = b + (Double(w[0]) ?? 0)
                func right() -> Bool { texts().contains { $0.contains(w[1]) } == (what == "see") }
                while !right(), CACurrentMediaTime() < end { await Hand.rest(30) }
                print(right() ? "좋음" : "실패", String(format: "%.1f초", CACurrentMediaTime() - b), step)
            case "texts": print(texts().joined(separator: " | "))
            case "say": print(describe(rest))
            case "shot": shot(rest)
            default: print("모르는 할 일: \(step)")
            }
        }
        exit(0)
    }

    /// Runs a fixed series of actions and prints how long each took. At lines starting with `@`, the caller measures memory.
    private func measure() async {
        let root = delegate.root!
        func wait(_ ms: Double) async { try? await Task.sleep(nanoseconds: UInt64(ms * 1e6)) }
        func drawn() { root.layoutSubtreeIfNeeded(); root.displayIfNeeded() }
        func timed(_ act: () async -> Void) async -> Int { let b = CACurrentMediaTime(); await act(); drawn(); return Int(((CACurrentMediaTime() - b) * 1000).rounded()) }
        func best(_ act: () async -> Void) async -> Int { var m = Int.max; for _ in 0..<5 { m = min(m, await timed(act)) }; return m }
        // Scroll to the end over 2 seconds and measure the longest stall
        func glide(_ move: (CGFloat) -> Void) async -> String {
            let b = CACurrentMediaTime(); var last = b, worst = 0.0, n = 0
            while CACurrentMediaTime() - b < 2 { move(CGFloat((CACurrentMediaTime() - b) / 2)); drawn(); await wait(16); let now = CACurrentMediaTime(); worst = max(worst, now - last); last = now; n += 1 }
            move(0)
            return "\(n)장면, 가장 긴 멈춤 \(Int(worst * 1000))ms"
        }
        await until { app.library != nil && app.setup != nil }
        drawn()
        print("목록이 나올 때까지(ms)", Int((ProcessInfo.processInfo.systemUptime - launchedAt) * 1000), "스크립트", app.library?.count ?? 0)
        await wait(1500); print("@목록만 그렸을 때")
        print("목록만 있을 때 요소 수", count(root))
        print("목록 다시 그리기(ms)", await best { app.drawLists() })
        print("보관함 새로 읽기(ms)", await best { await app.loadLibrary() })
        print("목록 끝까지 내리기", await glide { app.side.list.scroll(to: $0) }); await wait(1500); print("@목록을 끝까지 내린 뒤")
        if let long = app.library?.max(by: { $0.seconds < $1.seconds }) {
            print("5시간 영상 열기(ms)", await timed { await app.openScript(long) }, "문단", (app.main.body as? ReadBody)?.text.paras.count ?? 0)
        }
        print("긴 글을 열었을 때 요소 수", count(root)); await wait(1500); print("@5시간 영상을 연 뒤")
        print("긴 글 끝까지 내리기", await glide { app.main.scrollTop = (app.main.page.frame.height - app.main.contentView.bounds.height) * $0 }); await wait(1500); print("@긴 글을 끝까지 내린 뒤")
        app.side.find.value = "클로드"
        let b = CACurrentMediaTime()
        app.search()
        for _ in 0..<2000 where app.found == nil { await wait(1) }
        drawn()
        print("찾아서 그리기(ms)", Int(((CACurrentMediaTime() - b) * 1000).rounded()), "찾은 영상", app.found?.scripts.count ?? 0)
        await wait(1500); print("@찾은 뒤")
        app.side.find.value = ""; app.search()
        await wait(20000); print("@20초 가만히 둔 뒤")
        await wait(300)
    }

    private func long() async {
        let root = delegate.root!
        guard let s = app.library?.max(by: { $0.seconds < $1.seconds }) else { return }
        func drawn() { root.layoutSubtreeIfNeeded(); root.displayIfNeeded() }
        let b = CACurrentMediaTime()
        await app.openScript(s); drawn()
        let shown = CACurrentMediaTime()
        guard let text = (app.main.body as? ReadBody)?.text else { return }
        let first = app.main.page.frame.height
        var last = shown, worst = 0.0
        while CACurrentMediaTime() - shown < 1.5 { try? await Task.sleep(nanoseconds: 2_000_000); let now = CACurrentMediaTime(); worst = max(worst, now - last); last = now }
        print("글을 열어 보일 때까지 \(Int((shown - b) * 1000))ms · 그 뒤 가장 긴 멈춤 \(Int(worst * 1000))ms · 처음 높이 \(Int(first)) 다 배치한 높이 \(Int(app.main.page.frame.height)) · 문단 \(text.paras.count)")
        for n in [5, text.paras.count / 2, text.paras.count - 1] {
            if let other = app.library?.first(where: { $0.key != s.key }) { await app.openScript(other) }
            let b = CACurrentMediaTime()
            await app.openScript(s, words: "클로드", para: n); drawn()
            let time = CACurrentMediaTime() - b
            func at() -> Int { guard let t = (app.main.body as? ReadBody)?.text, let r = t.rect(of: n) else { return -1 }; return Int(app.main.contentView.convert(r, from: t).midY - app.main.contentView.bounds.minY) }
            let early = at()
            try? await Task.sleep(nanoseconds: 1_200_000_000); drawn()
            print("문단 \(n)로 열기 \(Int(time * 1000))ms · 화면에서의 자리 \(early) → \(at()) (화면 높이 \(Int(app.main.contentView.bounds.height)))")
        }
    }

    /// Saves what is visible in mid-animation.
    private func moving(_ path: String) {
        let root = delegate.root!, w = Int(root.bounds.width), h = Int(root.bounds.height)
        guard let layer = root.layer?.presentation(), let g = canvas(w, h) else { return }
        layer.render(in: g)
        print("오른쪽 칸이 보이는 자리", Int(root.main.layer?.presentation()?.frame.minX ?? -1), "끝난 자리", Int(root.main.frame.minX))
        if let image = g.makeImage(), let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]) { try? png.write(to: URL(fileURLWithPath: path)) }
    }

    private func uncovered() -> String {
        let root = delegate.root!, w = Int(root.bounds.width), h = Int(root.bounds.height)
        guard let layer = root.layer?.presentation(), let g = canvas(w, h) else { return "그리지 못했어요" }
        g.setFillColor(CGColor(red: 1, green: 0, blue: 1, alpha: 1)); g.fill(CGRect(x: 0, y: 0, width: w, height: h))
        layer.render(in: g)
        guard let data = g.data else { return "그리지 못했어요" }
        let px = data.bindMemory(to: UInt8.self, capacity: w * h * 4)
        // Pink stretches along the middle row
        var runs: [String] = [], start: Int? = nil
        let y = h / 2
        for x in 0...w {
            let pink = x < w && px[(y * w + x) * 4] > 250 && px[(y * w + x) * 4 + 1] < 5 && px[(y * w + x) * 4 + 2] > 250
            if pink, start == nil { start = x } else if !pink, let s = start { runs.append("\(s)~\(x)"); start = nil }
        }
        return "칠해지지 않은 자리: \(runs.isEmpty ? "없음" : runs.joined(separator: ", ")) (오른쪽 칸이 보이는 자리 \(Int(root.main.layer?.presentation()?.frame.minX ?? -1)))"
    }

    private func canvas(_ w: Int, _ h: Int) -> CGContext? {
        CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    }

    private func until(_ done: () -> Bool) async { for _ in 0..<600 where !done() { try? await Task.sleep(nanoseconds: 50_000_000) } }

    private func find(_ v: NSView, named: String) -> Pressable? {
        if let p = v as? Pressable, p.label == named, !p.isHidden { return p }
        for s in v.subviews.reversed() { if let hit = find(s, named: named) { return hit } }
        return nil
    }

    /// Every text on the screen.
    private func texts(_ v: NSView? = nil) -> [String] {
        let v = v ?? delegate.root!
        if v.isHidden || v.alphaValue < 0.05 { return [] }
        let own = (v as? Label)?.text.string ?? (v as? NSTextView)?.string ?? (v as? Pressable)?.label
        return (own.map { [$0] } ?? []) + v.subviews.flatMap { texts($0) }
    }

    private func count(_ v: NSView) -> Int { 1 + v.subviews.reduce(0) { $0 + count($1) } }

    private func describe(_ what: String) -> String {
        switch what {
        case "views": return "요소 \(count(delegate.root))"
        case "frames":
            let r = delegate.root!
            func f(_ v: NSView) -> String { "(\(Int(v.frame.minX)), \(Int(v.frame.width)))" }
            let moving = [r.main, r.main.page, r.side].map { $0.layer?.animationKeys() ?? [] }
            return "창이 보임 \(delegate.window.occlusionState.contains(.visible)) 걸린 움직임 \(moving) 보이는 자리 \(Int(r.main.layer?.presentation()?.frame.minX ?? -1)) 보이는 글의 왼쪽 \(Int((r.main.layer?.presentation()?.frame.minX ?? 0) + r.main.sidePad + (r.main.page.layer?.presentation()?.frame.minX ?? 0) - r.main.page.frame.minX)) 왼쪽 칸 \(f(r.side)) 오른쪽 칸 \(f(r.main)) 글의 왼쪽 여백 \(Int(r.main.sidePad)) 글 칸 \((r.main.body as? NSView).map(f) ?? "-") 왼쪽 내용 투명도 \(r.side.contentAlpha) 숨김 \(r.side.contentHidden)"
        case "focus": return "키보드를 받는 것: \(delegate.window.firstResponder.map { String(describing: type(of: $0)) } ?? "없음"), 떠 있는 창 \(delegate.root.sheets.map(\.name))"
        case "hit":
            // What gets a click at (40, 300) in the sidebar
            let root = delegate.root!
            return "누르면 받는 것: \(root.hitTest(NSPoint(x: 40, y: 300)).map { String(describing: type(of: $0)) } ?? "없음")"
        case "motion": return "동작 줄이기 \(Motion.still) 앱 숨김 \(NSApp.isHidden) 창 보임 \(delegate.window.isVisible) 접힘 \(delegate.window.isMiniaturized)"
        case "state": return "스크립트 \(app.library?.count ?? -1) 작업 \(app.jobs.map { "\($0.videoId.prefix(5)):\($0.state)" }) 준비 \(app.setup?.state ?? "?")"
        default: return what
        }
    }

    /// Saves the visible screen as a PNG.
    private func shot(_ path: String) {
        let root = delegate.root!
        root.layoutSubtreeIfNeeded()
        root.displayIfNeeded()
        guard let rep = root.bitmapImageRepForCachingDisplay(in: root.bounds) else { print("그림을 만들지 못했어요"); return }
        root.cacheDisplay(in: root.bounds, to: rep)
        guard let png = rep.representation(using: .png, properties: [:]) else { return }
        do { try png.write(to: URL(fileURLWithPath: path)) } catch { print("그림을 남기지 못했어요: \(error.localizedDescription)") }
    }
}

extension Array { subscript(safe i: Int) -> Element? { indices.contains(i) ? self[i] : nil } }
#endif
