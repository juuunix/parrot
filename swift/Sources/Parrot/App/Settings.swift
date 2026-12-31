// Model setup, the settings sheet, and changing the library folder.
import AppKit

extension App {
    /// Turns a path into "Home folder › Documents › Transcripts".
    private func placeOf(_ path: String) -> String {
        let inHome = !home.isEmpty && (path == home || path.hasPrefix(home + "/"))
        let rest = (inHome ? String(path.dropFirst(home.count)) : path).split(separator: "/").map(String.init)
        return ((inHome ? ["홈 폴더"] : []) + rest).joined(separator: " › ")
    }

    func loadSetup() async { if let r = try? await ask("setup.status", with: "state") { putSetup(Setup(r)) } }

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
        let justReady = before?.ready == false && v.ready
        if open == nil, justReady, let first = jobs.first(where: { $0.state != "failed" }) {
            // Show the waiting video if there is one, otherwise the hint for the first video
            openJob(first.videoId, chosen: false)
        } else if open == nil, justReady || before == nil {
            drawMain()
        } else if openIsJob, !justReady { drawWaiting() }
    }

    private func getModel(_ button: Button) {
        button.isEnabled = false
        Task {
            do { putSetup(Setup(try await ask("setup.download", with: "state"))) } catch {
                button.isEnabled = true
                toast(Failure(error).shown.title)
            }
        }
    }

    /// The reason and the button to show when the model is not being downloaded. No reason if the download was never started.
    func modelStop(_ what: String = "", kind: Button.Kind = .primary, size: Button.Size = .note) -> (why: String?, button: Button) {
        let v = setup!, stopped = v.state == "stopped", bad = stopped && ["no-space", "mismatch"].contains(v.failure?.reason ?? "")
        var b: Button!
        b = Button(bad ? "다시 시도" : stopped ? "이어서 다운로드" : "\(what)다운로드 · \(Words.giga(v.size))", kind: kind, size: size) { self.getModel(b) }
        return (bad ? v.failure?.title : stopped ? "다운로드가 중단됐어요. 이어서 받을 수 있어요." : nil, b)
    }

    private func modelBar() -> Bar {
        let bar = Bar()
        bar.value = setup.map { $0.got / $0.size } ?? 0
        bar.setAccessibilityLabel("모델 다운로드")
        return bar
    }
    private func metaLabel(_ s: String) -> Label {
        var style = TextStyle.meta
        style.tabular = true
        let label = Label(style.string(s, color: Color.muted))
        label.setFrameSize(label.size())
        return label
    }
    private func gotText(_ v: Setup) -> String { "\(Words.giga(v.got)) / \(Words.giga(v.size))" }

    private func modelRow() -> SettingRow {
        SettingRow { [unowned self] in
            let v = setup!, name = "음성 인식 모델"
            if v.state == "ready" {
                let models = v.models.map { "\($0.name) · \(Words.giga($0.size))" }.joined(separator: ", ")
                return .init(name: name, right: metaLabel("준비됨"), small: TextStyle.small.string(models, color: Color.muted))
            }
            if v.state == "downloading" { return .init(name: name, right: metaLabel(gotText(v)), wide: modelBar()) }
            let (why, button) = modelStop(size: .sheet)
            return .init(name: name, right: button, small: why.map { TextStyle.small.string($0, color: Color.error) })
        }
    }
    private func folderRow() -> SettingRow {
        SettingRow { [unowned self] in
            .init(name: "보관함 폴더", right: Button("변경", size: .sheet) { self.pickFolder() }, small: TextStyle.small.string(placeOf(setup?.library ?? ""), color: Color.muted))
        }
    }

    /// The first-launch screen. The logo and the area below it stay put when the state changes.
    func setupView() -> CenterBody {
        let body = CenterBody()
        body.maxWidth = 560
        let logo = Label(SideView.logo(size: 34))
        logo.setAccessibilityLabel("Parrot")
        let s = logo.size(); logo.setFrameSize(NSSize(width: s.width + 2, height: s.height + 2))
        let act = Box(); act.setFrameSize(NSSize(width: 280, height: 40))
        let draw = { [unowned self, weak body, weak act] in
            guard let body, let act, body.superview != nil || body.window == nil, let v = setup else { return }
            let now = v.state == "downloading"
            let stop = now ? nil : modelStop("모델 ", kind: .setup, size: .center)
            body.setText(now ? "모델을 다운로드하고 있어요." : stop?.why ?? "스크립트를 추출하려면 음성 인식 모델이 필요해요.", color: stop?.why != nil ? Color.error : Color.muted)
            act.removeAll()
            if now {
                let bar = modelBar(), l = metaLabel(gotText(v))
                bar.frame = NSRect(x: 0, y: 6, width: 280, height: 5); l.frame.origin = NSPoint(x: (280 - l.frame.width) / 2, y: 40 - l.frame.height)
                act.add(bar, l)
            } else if let b = stop?.button { b.frame = NSRect(x: 0, y: 0, width: 280, height: 40); act.addSubview(b) }
        }
        body.top = logo
        body.custom = act
        body.title.isHidden = true
        draw()
        body.build()
        liveRows.append((body, draw))
        return body
    }

    func openSettings() {
        guard root.sheets.isEmpty else { return }
        // If the state hasn't arrived yet, open once it has
        if setup == nil { Task { await loadSetup(); if setup != nil { openSettings() } }; return }
        refused = false
        let box = root.sheet("설정")
        box.bottomPad = 8
        let head = SpillBox(), title = Label(TextStyle.app.string("설정", color: Color.text)), close = IconButton(.stop, label: "닫기") { box.close() }
        head.add(title, close)
        head.onLayout = { h in
            let s = title.size()
            title.frame = NSRect(x: 0, y: (32 - s.height) / 2, width: s.width, height: s.height)
            close.frame.origin = NSPoint(x: h.bounds.width + 6 - 32, y: 0)
        }
        box.topPad = 20
        box.add(head, below: 12) { _ in 32 }
        let rows = [folderRow(), connectRow(), modelRow()]
        for r in rows { box.add(r) { r.height($0) } }
        liveRows += rows.map { r in (r, { r.redraw() }) }
        // Read the connection state after the sheet is up. Its dialog can't open over the settings
        putConnection(Shell.call("connection"))
        // If the connection file has to change, for example after moving the library here, ask once settings is closed
        box.onClose = { [unowned self] in if connection?.ask == true && root.sheets.isEmpty { askRenew() } }
    }

    /// Switches to the picked folder. If there are transcripts, asks first whether to move them.
    func changeLibrary(_ path: String) {
        if path == setup?.library { return }
        let set = { [self] (move: Bool) in
            if move { toast("스크립트를 옮기고 있어요.", stay: true) }
            Task {
                do {
                    let r = try await ask("library.set", ["path": path, "move": move])
                    let moved = Int(r.num("moved") ?? 0), left = Int(r.num("left") ?? 0)
                    let rest = left > 0 ? " \(left)개는 지우지 못해서 예전 폴더에도 남아 있어요." : ""
                    toast(moved == 0 ? "보관함 폴더를 바꿨어요." : "스크립트 \(moved)개를 새 폴더로 옮겼어요.\(rest)")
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
        let box = root.sheet("보관함 폴더 바꾸기")
        box.title("지금 있는 스크립트 \(n)개를 새 폴더로 옮길까요?"); box.text(placeOf(path))
        box.row([Button("취소", size: .sheet) { box.close() },
                 Button("그대로 두고 바꾸기", size: .sheet) { box.close(); set(false) },
                 Button("옮기기", kind: .primary, size: .sheet) { box.close(); set(true) }])
    }
}
