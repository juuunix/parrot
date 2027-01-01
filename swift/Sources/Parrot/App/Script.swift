// Opens, copies, renames, re-transcribes and deletes transcripts.
import AppKit

extension App {
    /// When opened from a search result, words is what was searched for and para is the index of the paragraph to center.
    func openScript(_ s: ScriptInfo, stay: Bool = false, words: String = "", para: Int? = nil) async {
        let key = s.key
        // A transcript the user clicked comes first
        if stay, reading != nil { return }
        if !stay, case .script(let o)? = open, o.key == key {
            leave()
            if o.words != words { o.words = words; drawMain() }
            showPara(para)
            return
        }
        // If this transcript is already being read, wait for that answer. Reading anew on every click would keep it from opening while clicks come faster than answers
        if !stay, let now = reading, now.key == key, CACurrentMediaTime() - now.since < 10 {
            reading = (key, now.since, words, para)
            return
        }
        opening += 1
        let mine = opening
        if !stay {
            // If this is a repeat request because the first took too long, carry on with the same wait and notice
            let same = reading?.key == key
            reading = (key, CACurrentMediaTime(), words, para)
            if !same { endWait(); watchWait() }
        }
        let r: Obj
        do { r = try await ask("script.read", s.videoId.map { ["videoId": $0] } ?? ["path": s.path], with: "paragraphs") } catch {
            if stay { return }
            if mine == opening { notOpened(error) }
            await loadLibrary()
            return
        }
        // Drop the answer if something else was picked meanwhile. If the same transcript was requested twice, the first answer wins
        if stay ? mine != opening : reading?.key != key { return }
        if !stay { opening += 1; endWait() }
        var words = words, para = para
        if !stay, let now = reading { words = now.words; para = now.para }
        reading = nil
        if stay && !isOpenScript(key) { return }
        // If the user started renaming meanwhile, it is read again when they finish
        if stay && (main.body as? ReadBody)?.editor != nil { return }
        let back = stay ? place() : nil
        if stay, case .script(let o)? = open { words = o.words }
        open = .script(OpenScript(key: key, script: Script(info: ScriptInfo(r), paragraphs: Para.list(r)), words: words))
        drawLists(); drawMain()
        if stay { back?(); return }
        main.scrollTop = 0
        showPara(para)
    }

    /// The clicked transcript could not be read.
    private func notOpened(_ error: Error) {
        reading = nil
        endWait()
        // No error code means the connection was lost; bad-file means the file is there but can't be read. Staying silent would look like the click did nothing
        if let e = error as? Failure, e.code.isEmpty || e.reason == "bad-file" { waitToast = toast(e.shown.title) }
        // Clear away a check screen whose check is over
        if case .check(let c)? = open, !c.asks, !checks.contains(where: { $0 === c }) { open = nil; drawLists(); drawMain() }
    }

    /// Centers the found paragraph.
    private func showPara(_ n: Int?) {
        guard let n, let read = main.body as? ReadBody, let r = read.text.rect(of: n) else { return }
        main.layoutSubtreeIfNeeded()
        let y = main.page.convert(r, from: read.text), high = main.contentView.bounds.height
        // Near the end, the estimated height may be too short to scroll there
        if read.text.partial, y.maxY + high > main.page.frame.height * 0.9 { read.text.settle(); main.relayout() }
        main.scrollTop = y.midY - high / 2
    }

    private func wholeText(_ s: Script) -> String {
        let head = [s.info.title, s.info.channel, s.info.videoId.map { Words.url($0) } ?? ""].filter { !$0.isEmpty }.joined(separator: "\n")
        return ([head] + s.paragraphs.map { "[\(Words.clock($0.at))] \($0.text)" }).joined(separator: "\n\n") + "\n"
    }

    func scriptView(_ o: OpenScript) -> ReadBody {
        let s = o.script, body = ReadBody(title: s.info.title, words: o.words)
        // Copying swaps only the icon for a moment; the button keeps its size
        var copyButton: IconButton!
        copyButton = IconButton(.copy, label: L("Copy")) { [unowned self] in
            copy(wholeText(s))
            copyButton.image.icon = .check; copyButton.label = L("Copied")
            copyTimer?.invalidate()
            copyTimer = Timer.scheduledTimer(withTimeInterval: 2, repeats: false) { _ in
                MainActor.assumeIsolated { copyButton.image.icon = .copy; copyButton.label = L("Copy") }
            }
        }
        var more: IconButton!
        more = IconButton(.more, label: L("More")) { [unowned self] in openMenu(more, o) }
        body.tools = [copyButton] + (s.info.videoId.map { [youtubeIcon($0)] } ?? []) + [more]
        body.setMeta(Words.dots(s.info.channel, Words.length(s.info.seconds), Words.day(s.info.written)))
        body.text.videoId = s.info.videoId
        body.text.words = o.words
        body.text.onTime = { [unowned self] at in if let id = s.info.videoId { openURL(Words.url(id, at: at)) } }
        body.text.set(s.paragraphs)
        body.text.onSettled = { [unowned self] in main.relayout() }
        body.note = noteFor(o)
        body.build()
        return body
    }

    // ── More menu ──
    func closeMenu(back: Bool = false) {
        guard let m = menu else { return }
        menu = nil
        if let mon = m.monitor { NSEvent.removeMonitor(mon) }
        m.box.removeFromSuperview()
        m.button.open = false
        if back, NSApp.isFullKeyboardAccessEnabled { root.window?.makeFirstResponder(m.button) }
    }

    private func openMenu(_ button: IconButton, _ o: OpenScript) {
        if menu != nil { closeMenu(); return }
        let s = o.script.info
        var items: [(String, () -> Void)?] = [(L("Rename"), { self.rename(o) }), (L("Show file"), { self.reveal(o.script.info.path) })]
        // Without a link we don't know the video, so it can't be transcribed again
        if s.videoId != nil { items.append((L("Transcribe again"), { self.askRedo(o.script.info) })) }
        // nil is a separator
        items += [nil, (L("Delete"), { self.trash(o.script.info) })]
        let box = MenuView(items)
        box.onClose = { [unowned self] back in closeMenu(back: back) }
        // Place it below the toolbar, aligned with its right end
        let b = root.overlay.convert(button.bounds, from: button)
        box.frame.origin = NSPoint(x: b.maxX - 160, y: b.minY + 1 + 38)
        root.overlay.addSubview(box)
        button.open = true
        let monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [unowned self] e in
            guard let m = menu else { return e }
            let p = e.locationInWindow
            if !m.box.frame.contains(root.overlay.convert(p, from: nil)) && !m.button.bounds.contains(m.button.convert(p, from: nil)) { closeMenu() }
            return e
        }
        menu = (box, button, monitor)
        box.focusFirst()
    }

    func redo(_ s: ScriptInfo, model: String?) {
        guard let id = s.videoId else { return }
        if jobs.contains(where: { $0.videoId == id && $0.redo && $0.state != "failed" }) { toast(L("This video is already in the list.")); return }
        Task {
            do {
                var p: Obj = ["videoId": id]
                if let model { p["model"] = model }
                putJob(Job(try await ask("script.redo", p).obj("video") ?? [:]))
            } catch { toast(Failure(error).shown.title); return }
            drawNote()
        }
    }

    /// Edits the title in place.
    private func rename(_ o: OpenScript) {
        guard let read = main.body as? ReadBody else { return }
        let s = o.script.info
        // Stop waiting for another transcript. If the screen changed during the edit, the edit would be lost
        leave()
        read.rename { [self] name in
            // Read what was put off during the edit
            guard let name else { Task { await loadLibrary() }; return }
            read.setTitle(name)
            Task {
                do {
                    var p: Obj = s.videoId.map { ["videoId": $0] } ?? ["path": s.path]
                    p["title"] = name
                    let r = try await ask("script.rename", p)
                    // A file without a link is identified by its path, so follow it to the new one
                    if s.videoId == nil, let path = r.str("path") { o.key = path }
                    o.script.info.title = r.str("title") ?? name
                    if let path = r.str("path") { o.script.info.path = path }
                    read.setTitle(o.script.info.title)
                    await loadLibrary()
                } catch {
                    let e = Failure(error)
                    read.setTitle(s.title)
                    await loadLibrary()
                    toast(e.reason == "bad-request" ? L("Couldn’t rename it.") : e.shown.title)
                }
            }
        }
    }

    func askRedo(_ s: ScriptInfo) {
        let models = setup?.models ?? []
        let box = root.sheet(L("Transcribe again"))
        box.title(L("Transcribe this video again?")); box.text(L("The new transcript replaces the current one."))
        let pick = SelectRow(name: L("Model"), options: models.map { ($0.name, "\($0.name) · \(Words.giga($0.size))") })
        box.add(pick, above: 16) { _ in 40 }
        box.row([Button(L("Cancel"), size: .sheet) { box.close() }, Button(L("Transcribe again"), kind: .primary, size: .sheet) { box.close(); self.redo(s, model: pick.value) }])
    }

    /// Moves it to the Trash without asking, and offers an undo for 5 seconds.
    private func trash(_ s: ScriptInfo) {
        let was = open
        if isOpenScript(s.key) { open = nil; drawLists(); drawMain() }
        Task {
            let undo: Double
            do { undo = try await ask("script.trash", ["path": s.path]).num("undo") ?? 0 } catch {
                if open == nil { open = was; drawLists(); drawMain() }
                toast(Failure(error).shown.title)
                return
            }
            toastTimed(L("Moved to the Trash."), L("Undo")) {
                Task {
                    do { _ = try await Shell.shared.ask("script.restore", ["undo": undo]) } catch {
                        self.toast(Failure(error).shown.title)
                        return
                    }
                    await self.loadLibrary()
                    if self.open == nil { await self.openScript(s) }
                }
            }
        }
    }

    // ── When a transcript is slow to open ──
    /// Show a notice after waiting this long. The slowest open measured was 2.8 s, with two transcriptions running at once.
    static let long = 5.0
    /// Watches the wait for the clicked transcript. Time without a connection doesn't count, since the note at the top already covers that.
    private func watchWait() {
        waitTurn += 1
        let mine = waitTurn
        Task { [weak self] in
            var waited = 0.0
            while true {
                try? await Task.sleep(nanoseconds: 250_000_000)
                guard let self, self.waitTurn == mine, self.reading != nil else { return }
                waited = self.tries > 0 ? 0 : waited + 0.25
                // If another toast such as an undo is up, wait until it is gone
                if waited >= App.long, !self.root.hasToast { self.waitToast = self.toast(L("This transcript is taking a while to open."), stay: true) }
            }
        }
    }
    func endWait() {
        waitTurn += 1
        if let t = waitToast, t.superview != nil { root.showToast(nil) }
        waitToast = nil
    }
}
