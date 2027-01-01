// Finds out which video a link points to, and starts the transcription.
import AppKit

extension App {
    func openCheck(_ c: Check) {
        leave()
        if isOpenCheck(c) { return }
        open = .check(c)
        drawLists(); drawMain()
        main.scrollTop = 0
    }
    private func dropCheck(_ c: Check) { checks.removeAll { $0 === c } }

    /// A link the user entered is transcribed as soon as the video is known. With asks, a button asks first.
    func check(asks: Bool = false) {
        let url = side.link.trimmed
        if url.isEmpty { return }
        if let again = checks.first(where: { $0.url == url }) { clearLink(); openCheck(again); return }
        say("")
        leave()
        // Even if it is refused, the user has already tried this link. Don't fill it in again when they come back
        Shell.call("used", ["url": url])
        let before = open, back = place(), shown = (root: root, body: main.body, parts: jobParts)
        let mine = Check(url: url, asks: asks)
        open = .check(mine)
        // A link to transcribe right away joins the list in progress, and the field is cleared for the next one
        if !asks { checks.append(mine); clearLink() }
        drawLists(); drawMain()
        // Go back to what was open before the check
        let goBack = { [self] in
            if case .check(let c)? = before, !checks.contains(where: { $0 === c }) { open = nil } else { open = before }
            drawLists()
            if shown.root === root, let parts = shown.parts, let j = job(parts.id), j.state != "failed" {
                // Put a running job's text back as it was instead of reading it again, so the reading position survives
                closeMenu(); drawTop()
                main.show(shown.body)
                jobParts = parts
                drawJob()
            } else { drawMain() }
            back()
        }
        mine.cancel = { [self] in
            mine.off = true; dropCheck(mine)
            if asks { clearLink() }
            if isOpenCheck(mine) { goBack() } else { drawLists() }
        }
        Task {
            let found: Obj
            do { found = try await ask("video.check", ["url": url]) } catch { refuse(mine, Failure(error), goBack: goBack); return }
            if mine.off || (asks && !isOpenCheck(mine)) { return }
            let state = found.str("state"), video = found.obj("video") ?? [:]
            if state != "new" { await showKnown(mine, video, done: state == "done", queued: state == "queued"); return }
            mine.video = Video(video)
            if asks { drawMain() } else { start(mine) }
        }
    }

    /// This video can't be transcribed. If the user is looking at it, show the reason there.
    private func refuse(_ mine: Check, _ e: Failure, goBack: () -> Void) {
        dropCheck(mine)
        if !watches(mine) {
            drawLists()
            if !mine.asks && !mine.off { toast(e.shown.title) }
            return
        }
        // If the link itself is wrong, go back to what was being read and say so below the field
        if e.code == "E-01" {
            goBack()
            if side.link.value.isEmpty { side.link.value = mine.url }
            say(e.shown.title, bad: true)
            return
        }
        open = .refused(e)
        drawLists(); drawMain()
    }

    /// The video is already transcribed or in the list. Open it and say so.
    private func showKnown(_ mine: Check, _ video: Obj, done: Bool, queued: Bool) async {
        dropCheck(mine)
        if mine.asks { clearLink() }
        if queued { putJob(Job(video)) }
        drawLists()
        let known = done ? L("This video is already transcribed.") : L("This video is already in the list.")
        // If the user opened something else meanwhile, don't interrupt; just show a toast
        if !watches(mine) { toast(known); return }
        if done { await openKnown(ScriptInfo(video), known); return }
        openJob(video.str("videoId") ?? "")
        toast(known)
    }

    /// Opens a video that was transcribed before and says so, with a button to do it again.
    func openKnown(_ s: ScriptInfo, _ known: String) async {
        await openScript(s)
        // It couldn't be read, or the user picked something else meanwhile
        guard isOpenScript(s.key) else { return }
        // Already being done again. The note above the transcript says so
        if let j = job(s.key), j.redo, j.state != "failed" { toast(known); return }
        toastTimed(known, L("Transcribe again")) { [unowned self] in
            // The question doesn't name the video, so show which one it is about
            if isOpenScript(s.key) { askRedo(s); return }
            Task { await openScript(s); if isOpenScript(s.key) { askRedo(s) } }
        }
    }

    private func clearLink() { side.link.value = ""; say("") }

    func start(_ mine: Check) {
        guard let id = mine.video?.videoId, !mine.busy else { return }
        mine.busy = true
        if mine.asks && isOpenCheck(mine) { drawMain() }
        Task {
            let made: Obj
            do { made = try await ask("job.add", ["videoId": id]) } catch {
                let e = Failure(error)
                dropCheck(mine)
                if watches(mine) { open = .refused(e); drawMain() } else if !mine.off { toast(e.shown.title) }
                drawLists()
                return
            }
            if mine.asks && side.link.trimmed == mine.url { clearLink() }
            dropCheck(mine)
            let video = made.obj("video") ?? [:]
            if made.str("state") == "done" {
                drawLists()
                if watches(mine) { await openScript(ScriptInfo(video)) }
                return
            }
            if mine.off { _ = try? await Shell.shared.ask("job.stop", ["videoId": id]); return }
            putJob(Job(video))
            // If the user has clicked another transcript, keep it. The screen switches to it when it arrives
            if isOpenCheck(mine) { openJob(id, from: mine, chosen: false) }
        }
    }

    /// The link alone is enough to open the original video, even before its info arrives.
    private func idIn(_ url: String) -> String? {
        guard let r = try? NSRegularExpression(pattern: "(?:youtu\\.be/|[?&]v=|/(?:shorts|live|embed)/)([\\w-]{11})(?![\\w-])"),
              let m = r.firstMatch(in: url, range: NSRange(location: 0, length: (url as NSString).length)) else { return nil }
        return (url as NSString).substring(with: m.range(at: 1))
    }
    func youtubeButton(_ id: String?) -> Button {
        let b = Button(L("Open in YouTube"), size: .center) { if let id { self.openURL(Words.url(id)) } }
        b.isEnabled = id != nil
        return b
    }
    func youtubeIcon(_ id: String) -> IconButton { IconButton(.youtube, label: L("Open in YouTube")) { self.openURL(Words.url(id)) } }

    func checkView(_ o: Check) -> CenterBody {
        let v = o.video, settled = v != nil && o.asks && !o.busy
        let cancel = Button(L("Cancel"), size: .center) { o.cancel() }
        cancel.isEnabled = !o.busy
        // When asking, show the whole thumbnail; otherwise this leads straight into the transcription screen
        o.flow.show(v?.videoId, goal: settled ? 1 : 0, rest: settled ? 1 : 0)
        let body = CenterBody()
        body.top = o.flow
        // When transcribing right away, this looks like the loading screen from the start. The title appears in place once known
        if o.asks || v != nil { body.setTitle(v?.title ?? L("Getting video details"), fresh: !o.busy) } else { body.setBlankTitle() }
        if o.asks {
            // Reserve the line so the buttons don't move when the info arrives
            body.setText(v.map { Words.dots($0.channel, Words.length($0.seconds)) } ?? "\u{a0}", tabular: true)
            let go = Button(L("Transcribe"), kind: .primary, size: .center) { self.start(o) }
            go.isEnabled = v != nil && !o.busy
            body.buttons = [cancel, go]
        } else {
            let ahead = aheadOfCheck(o)
            body.setText(ahead > 0 ? L("Waiting · {0} ahead", "\(ahead)") : App.loading, tabular: true)
            body.bar = Bar()
            body.buttons = [cancel, youtubeButton(v?.videoId ?? idIn(o.url))]
        }
        body.build(scope: v?.videoId ?? idIn(o.url) ?? o.url)
        return body
    }

    /// Thumbnails arrive a little later. Try again to load the ones that are still blank.
    func refreshThumbs() {
        let top = (main.body as? CenterBody)?.top
        (top as? Thumb)?.load()
        (top as? Bubbles)?.load()
        side.list.reloadThumbs()
    }
}
