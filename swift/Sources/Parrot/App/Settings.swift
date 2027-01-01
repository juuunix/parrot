// Model setup, the settings sheet, and changing the library folder.
import AppKit

extension App {
    /// Turns a path into "Home folder › Documents › Transcripts".
    private func placeOf(_ path: String) -> String {
        let inHome = !home.isEmpty && (path == home || path.hasPrefix(home + "/"))
        let rest = (inHome ? String(path.dropFirst(home.count)) : path).split(separator: "/").map(String.init)
        return ((inHome ? [L("Home")] : []) + rest).joined(separator: " › ")
    }

    func loadSetup() async { if let r = try? await ask("setup.status", ["languages": Locale.preferredLanguages], with: "state") { putSetup(Setup(r)) } }

    func putSetup(_ v: Setup) {
        let before = setup
        // The skill file contains the library path
        if before == nil || before?.library != v.library { putConnection(Shell.call("connection")) }
        setup = v
        let waiters = setupWaiters; setupWaiters = []
        DispatchQueue.main.async { waiters.forEach { $0() } }
        // Videos can be added once the model is downloaded
        side.link.isEnabled = v.ready
        settingRows.forEach { $0() }
        let started = before != nil && before?.state != v.state
        if before == nil || before?.ready != v.ready || started { drawTop(); drawLists(); if openIsJob { drawWaiting() } }
        // The download went on after the settings were closed, and then stopped
        if before?.state == "downloading", v.ready, let failure = v.failure, !inSettings { toast(failure.shown.title) }
        let justReady = before?.ready == false && v.ready
        if open == nil, justReady, let first = jobs.first(where: { $0.state != "failed" }) {
            // Show the waiting video if there is one, otherwise the hint for the first video
            openJob(first.videoId, chosen: false)
        } else if open == nil, justReady || before == nil {
            drawMain()
        } else if openIsJob, !justReady { drawWaiting() }
    }

    /// Switches to a model, downloading it first if it isn't here.
    private func useModel(_ name: String, _ button: Button? = nil) {
        button?.isEnabled = false
        Task {
            do { putSetup(Setup(try await ask("setup.use", ["model": name], with: "state"))) } catch {
                button?.isEnabled = true
                toast(Failure(error).shown.title)
                settingRows.forEach { $0() }
            }
        }
    }
    private func cancelModel() { Task { if let r = try? await ask("setup.cancel", with: "state") { putSetup(Setup(r)) } } }

    /// The models to choose from. The ones that aren't here say so.
    func modelOptions() -> [PickBox.Option] { (setup?.models ?? []).map { .init(value: $0.name, title: $0.name, note: $0.ready ? nil : L("Download needed")) } }
    private func words(_ model: String) -> (String, String?) {
        model == "TinyASR" ? (L("Transcribes quickly"), L("Downloads a separate model for each language")) : (L("Transcribes more slowly"), L("Transcribes many languages with one model"))
    }

    /// The reason and the button to show when there is no model and none is being downloaded. No reason if the download was never started.
    func modelStop(size: Button.Size = .note) -> (why: String?, button: Button) {
        let v = setup!, name = firstPick ?? (v.target.isEmpty ? "TinyASR" : v.target), model = v.models.first { $0.name == name }
        let mine = name == v.target, bad = mine && ["no-space", "mismatch"].contains(v.failure?.reason ?? ""), begun = model?.begun ?? false
        var b: Button!
        b = Button(bad ? L("Retry") : begun ? L("Resume download") : L("Download · {0}", Words.bytes(model?.size ?? 0)), kind: .primary, size: size) { self.useModel(name, b) }
        return (bad ? v.failure?.shown.title : begun || mine && v.failure != nil ? L("The download stopped. You can pick up where it left off.") : nil, b)
    }

    private func makeBar() -> Bar {
        let bar = Bar()
        bar.value = setup.map { $0.got / $0.size } ?? 0
        bar.setAccessibilityLabel(L("Model download"))
        return bar
    }
    /// "12 MB / 43 MB"
    private func progressText(_ v: Setup, align: NSTextAlignment) -> NSAttributedString {
        TextStyle.count.string(Words.bytes(v.got, slash: v.size), color: Color.muted, align: align)
    }

    /// A model name with the Korean object particle, which follows how the name is read aloud.
    private func object(_ model: String) -> String { inKorean ? model + (model == "TinyASR" ? "을" : "를") : model }

    private func modelRow() -> SettingRow {
        SettingRow { [unowned self] in
            let v = setup!, name = L("Speech recognition model")
            if v.state == "downloading" {
                let small = v.ready ? TextStyle.small.string(L("Using {0} while {1} downloads", object(v.use), object(v.target)), color: Color.muted) : nil
                let bar = makeBar(), right = downloadBox(v)
                modelBar = bar
                count()
                return .init(name: name, right: right, small: small, wide: bar)
            }
            if !v.ready {
                let (why, button) = modelStop(size: .sheet)
                return .init(name: name, right: button, small: why.map { TextStyle.small.string($0, color: Color.error) })
            }
            let pick = PickBox(modelOptions(), value: v.use, label: name)
            pick.onPick = { [unowned self] in useModel($0) }
            let (one, two) = words(v.use)
            let about = TextStyle.small.string([one, two].compactMap { $0 }.joined(separator: "\n"), color: Color.muted)
            return .init(name: name, right: pick, small: v.failure.map { TextStyle.small.string($0.shown.title, color: Color.error) } ?? about)
        }
    }
    /// How much has arrived, and the button that stops it. `count` fills in the numbers.
    private func downloadBox(_ v: Setup) -> Box {
        // Wide enough for the largest numbers, so that nothing moves while it counts
        let got = Label(TextStyle.count.string(Words.bytes(v.size, slash: v.size), color: Color.muted, align: .right))
        let cancel = Button(L("Cancel"), size: .sheet) { self.cancelModel() }, box = Box()
        got.setFrameSize(got.size())
        got.frame.size.width += 4
        box.setFrameSize(NSSize(width: got.frame.width + 14 + cancel.frame.width, height: 32))
        got.frame.origin = NSPoint(x: 0, y: (32 - got.frame.height) / 2)
        cancel.frame.origin = NSPoint(x: got.frame.width + 14, y: 0)
        box.add(got, cancel)
        modelGot = got
        return box
    }
    /// Moves the bar and the numbers in settings. Redrawing the row would replace the button under the mouse. False if they aren't there.
    @discardableResult
    private func count() -> Bool {
        guard let v = setup, v.state == "downloading", let bar = modelBar, let got = modelGot else { return false }
        bar.value = v.got / max(v.size, 1)
        got.text = progressText(v, align: .right)
        return bar.window != nil
    }

    private func languageRow() -> SettingRow {
        SettingRow { [unowned self] in
            // Each language is written in itself, so that anyone can find theirs
            let pick = PickBox([.init(value: "", title: L("Same as Mac")), .init(value: "en", title: "English"), .init(value: "ko", title: "한국어")], value: chosenLanguage ?? "", label: L("App language"))
            pick.onPick = { [unowned self] in
                chosenLanguage = $0.isEmpty ? nil : $0
                Shell.call("setting.set", ["name": "language", "value": $0.isEmpty ? NSNull() : $0 as Any])
                applyLanguage()
                relabel()
            }
            return .init(name: L("App language"), right: pick)
        }
    }
    private func folderRow() -> SettingRow {
        SettingRow { [unowned self] in
            .init(name: L("Library folder"), right: Button(L("Change"), size: .sheet) { self.pickFolder() }, small: TextStyle.small.string(placeOf(setup?.library ?? ""), color: Color.muted))
        }
    }

    /// The first-launch screen: pick a model, then watch it download.
    func setupView() -> CenterBody {
        let body = CenterBody()
        body.maxWidth = 560
        let logo = Label(SideView.logo(size: 34))
        logo.setAccessibilityLabel("Parrot")
        let s = logo.size(); logo.setFrameSize(NSSize(width: s.width + 2, height: s.height + 2))
        let act = Box()
        weak var bar: Bar?, got: Label?
        let draw = { [unowned self, weak body, weak act] in
            guard let body, let act, body.superview != nil || body.window == nil, let v = setup else { return }
            let now = v.state == "downloading"
            if now, let bar, let got {
                bar.value = v.got / v.size
                got.text = progressText(v, align: .center)
                return
            }
            act.removeAll()
            if now {
                (bar, got) = putProgress(v, in: act)
                body.setText(L("Downloading {0}.", v.target))
            } else {
                let why = putModels(v, in: act)
                body.setText(why ?? L("Choose a speech recognition model for your transcripts."), color: why != nil ? Color.error : Color.muted)
            }
            if body.superview != nil { main.relayout() }
        }
        body.top = logo
        body.custom = act
        body.title.isHidden = true
        draw()
        body.build()
        liveRows.append((body, draw))
        return body
    }

    private func putProgress(_ v: Setup, in box: Box) -> (Bar, Label) {
        let bar = makeBar(), got = Label(progressText(v, align: .center)), w = ModelCard.wide
        bar.frame = NSRect(x: (w - 280) / 2, y: 6, width: 280, height: 5)
        got.frame = NSRect(x: 0, y: 23, width: w, height: 20)
        box.add(bar, got)
        box.setFrameSize(NSSize(width: w, height: 43))
        return (bar, got)
    }

    /// A card for each model, and the button that downloads the chosen one. Returns why an earlier download stopped.
    private func putModels(_ v: Setup, in box: Box) -> String? {
        if firstPick == nil { firstPick = v.target.isEmpty ? "TinyASR" : v.target }
        let (why, button) = modelStop(size: .center), w = ModelCard.wide
        var y: CGFloat = 0
        for m in v.models {
            let (one, two) = words(m.name), tiny = m.name == "TinyASR"
            let size = Words.dots(tiny ? Words.language(v.language) : nil, Words.bytes(m.size))
            let card = ModelCard(name: m.name, words: one, more: two, size: size, recommended: tiny, on: m.name == firstPick) { [unowned self] in
                firstPick = m.name
                settingRows.forEach { $0() }
            }
            card.frame.origin = NSPoint(x: 0, y: y)
            y += card.frame.height + 8
            box.addSubview(card)
        }
        button.frame = NSRect(x: 0, y: y + 8, width: w, height: 40)
        box.addSubview(button)
        box.setFrameSize(NSSize(width: w, height: y + 48))
        return why
    }

    func openSettings() {
        guard root.sheets.isEmpty else { return }
        // If the state hasn't arrived yet, open once it has
        if setup == nil { Task { await loadSetup(); if setup != nil { openSettings() } }; return }
        refused = false
        let box = root.sheet(L("Settings"))
        box.bottomPad = 8
        let head = SpillBox(), title = Label(TextStyle.app.string(L("Settings"), color: Color.text)), close = IconButton(.stop, label: L("Close")) { box.close() }
        head.add(title, close)
        head.onLayout = { h in
            let s = title.size()
            title.frame = NSRect(x: 0, y: (32 - s.height) / 2, width: s.width, height: s.height)
            close.frame.origin = NSPoint(x: h.bounds.width + 6 - 32, y: 0)
        }
        box.topPad = 20
        box.add(head, below: 12) { _ in 32 }
        let model = modelRow(), rows = [folderRow(), languageRow(), model, connectRow(), updateRow()]
        for r in rows { box.add(r) { r.height($0) } }
        liveRows += rows.map { r in (r, { [unowned self] in if r !== model || !count() { r.redraw() } }) }
        // Read the connection state after the sheet is up. Its dialog can't open over the settings
        putConnection(Shell.call("connection"))
        // If the connection file has to change, for example after moving the library here, ask once settings is closed
        box.onClose = { [unowned self] in if connection?.ask == true && root.sheets.isEmpty { askRenew() } }
    }

    /// Switches to the picked folder. If there are transcripts, asks first whether to move them.
    func changeLibrary(_ path: String) {
        if path == setup?.library { return }
        let set = { [self] (move: Bool) in
            if move { toast(L("Moving transcripts…"), stay: true) }
            Task {
                do {
                    let r = try await ask("library.set", ["path": path, "move": move])
                    let moved = Int(r.num("moved") ?? 0), left = Int(r.num("left") ?? 0)
                    let rest = left == 0 ? "" : " " + (left == 1 ? L("1 couldn’t be deleted, so it’s still in the old folder too.") : L("{0} couldn’t be deleted, so they’re still in the old folder too.", "\(left)"))
                    toast(moved == 0 ? L("Library folder changed.") : (moved == 1 ? L("Moved 1 transcript to the new folder.") : L("Moved {0} transcripts to the new folder.", "\(moved)")) + rest)
                    // Transcripts left in the old folder are not in the new library. Close the open one rather than report it as deleted
                    // A file without a link is identified by its path, so after a move it has to be picked again
                    switch open {
                    case .gone?: open = nil
                    case .script(let o)?: if !move || o.script.info.videoId == nil { open = nil }
                    default: break
                    }
                    await loadLibrary()
                } catch { toast(Failure(error).shown.title) }
                await loadSetup()
            }
        }
        // Transcripts kept aside as unsaved move to the new library whichever folder is picked
        let n = library?.filter { !$0.unsaved }.count ?? 0
        if n == 0 { set(false); return }
        let box = root.sheet(L("Change library folder"))
        box.title(n == 1 ? L("Move your transcript to the new folder?") : L("Move your {0} transcripts to the new folder?", "\(n)")); box.text(placeOf(path))
        box.row([Button(L("Cancel"), size: .sheet) { box.close() },
                 Button(L("Leave them"), size: .sheet) { box.close(); set(false) },
                 Button(L("Move"), kind: .primary, size: .sheet) { box.close(); set(true) }])
    }
}
