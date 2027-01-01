// The screen of a running job. Shows progress and new text, and turns into the transcript when done.
import AppKit

/// The parts of the job screen drawn right now.
@MainActor
final class JobParts {
    let id: String, reading: Bool, asks: Bool
    var flow: Bubbles?
    let cancel: Pressable
    let view: any Body
    var asked = 0, latest: [Para] = [], writing = false, live = false
    init(id: String, reading: Bool, asks: Bool = false, flow: Bubbles?, cancel: Pressable, view: any Body) { self.asks = asks; self.id = id; self.reading = reading; self.flow = flow; self.cancel = cancel; self.view = view }
}

extension App {
    /// from is the check screen we came from. Its dot wave carries on, and only a title shown for the first time fades in.
    func openJob(_ id: String, from: Check? = nil, chosen: Bool = true) {
        if chosen { leave() }
        if isOpenJob(id) { return }
        open = .job(OpenJob(key: id, flow: from?.flow, fresh: from.map { !$0.asks } ?? false))
        drawLists(); drawMain()
        main.scrollTop = 0
    }

    private func jobMeta(_ j: Job) -> String {
        if let need = j.need { return need.text }
        if j.state == "waiting", aheadOf(j) == 1, case .job(let o)? = open, o.key == j.videoId, o.next { return L("Up next, right after the current video.") }
        if j.state == "waiting" { let ahead = aheadOf(j); return ahead > 0 ? L("Waiting · {0} ahead", "\(ahead)") : App.loading }
        return j.retrying ? L("Having trouble reaching YouTube. Trying again.") : stateText(j)
    }

    /// Centered while the video loads, then a reading screen once it has loaded.
    func jobView(_ j: Job, _ o: OpenJob) -> any Body {
        if j.state == "failed" { return failedView(j) }
        let parts = j.reading ? readingParts(j) : loadingParts(j, o)
        jobParts = parts
        drawWaiting()
        return parts.view
    }

    private func failedView(_ j: Job) -> CenterBody {
        let f = j.failure ?? Failure(nil), shown = f.shown
        // Reasons that trying again won't change
        let useless = ["removed", "login", "country", "empty"].contains(f.reason)
        let body = CenterBody()
        let thumb = Thumb(id: j.videoId, width: 280, radius: Radius.l)
        thumb.appear()
        body.top = thumb
        body.setTitle(shown.title)
        body.setText(shown.hint.isEmpty ? nil : shown.hint)
        if f.reason == "unknown" {
            body.buttons.append(Button(L("Show log file"), size: .center) { if let p = Shell.call("newest-log").str("path") { self.reveal(p) } })
        }
        body.buttons.append(Button(L("Remove"), kind: useless ? .primary : .plain, size: .center) { self.dropJob(j.videoId) })
        if !useless {
            var again: Button!
            again = Button(L("Try again"), kind: .primary, size: .center) { self.retryJob(again, j.videoId) }
            body.buttons.append(again)
        }
        body.build(scope: j.videoId)
        return body
    }

    private func readingParts(_ j: Job) -> JobParts {
        // On the reading screen all buttons are icons, as on the transcript screen
        let cancel = IconButton(.stop, label: L("Cancel")) { self.askStop(j.videoId) }
        let body = ReadBody(title: j.title)
        body.tools = [youtubeIcon(j.videoId), cancel]
        body.bar = Bar()
        body.text.videoId = j.videoId
        body.text.onTime = { at in self.openURL(Words.url(j.videoId, at: at)) }
        body.next = [Shimmer(pale: false), Shimmer(pale: false)]
        body.build()
        return JobParts(id: j.videoId, reading: true, flow: nil, cancel: cancel, view: body)
    }

    private func loadingParts(_ j: Job, _ o: OpenJob) -> JobParts {
        let flow = o.flow ?? Bubbles()
        o.flow = flow
        // While a model downloads, this stops only that
        let cancel = Button(L("Cancel"), size: .center) { if let now = self.job(j.videoId)?.need, now.state == "downloading" { self.disagree(j.videoId) } else { self.dropJob(j.videoId) } }
        let body = CenterBody()
        body.top = flow
        body.setTitle(j.title, fresh: o.fresh)
        body.setText("", tabular: true)
        if let need = j.need, j.asks { body.buttons = [cancel, Button(need.agree, kind: .primary, size: .center) { self.agree(j.videoId) }] }
        else { body.bar = Bar(); body.buttons = [cancel, youtubeButton(j.videoId)] }
        body.build(scope: j.videoId)
        if j.need != nil { o.next = true }
        return JobParts(id: j.videoId, reading: false, asks: j.asks, flow: flow, cancel: cancel, view: body)
    }

    private func retryJob(_ button: Button, _ id: String) {
        button.isEnabled = false
        Task {
            do {
                let r = try await ask("job.retry", ["videoId": id])
                putJob(Job(r.obj("video") ?? [:]))
                await loadJobs()
            } catch { button.isEnabled = true; toast(Failure(error).shown.title) }
        }
    }

    func drawWaiting() {
        guard let parts = jobParts, let j = job(parts.id) else { return }
        if let read = parts.view as? ReadBody {
            read.setMeta(Words.dots(j.channel, jobMeta(j)))
            read.bar?.value = j.percent / 100
        } else if let center = parts.view as? CenterBody {
            center.setText(jobMeta(j), color: j.need?.failure != nil ? Color.error : Color.muted, tabular: true)
            center.bar?.value = j.need.map { $0.got / max($0.size, 1) } ?? j.percent / 100
        }
        // With other videos ahead nothing is happening yet, so show only the thumbnail
        let rests = j.asks || j.state == "waiting" && aheadOf(j) > 0
        if let need = j.need, !rests { parts.flow?.show(j.videoId, goal: need.got / max(need.size, 1)); return }
        parts.flow?.show(j.videoId, goal: rests ? 1 : j.state == "downloading" ? j.progress : 0, rest: rests ? 1 : 0)
    }

    /// Updates the progress and appends new text.
    func drawJob() {
        guard case .job(let o)? = open, let j = job(o.key), j.state != "failed", let parts = jobParts, parts.id == j.videoId else { drawMain(); return }
        if j.reading != parts.reading || j.asks != parts.asks {
            let focused = root.window?.firstResponder === parts.cancel, move = j.reading != parts.reading ? moving(parts) : settling(parts)
            drawMain()
            if let now = jobParts { if now.reading { now.live = true }; move(now) }
            if focused, let c = jobParts?.cancel { root.window?.makeFirstResponder(c) }
            return
        }
        drawWaiting()
        if parts.reading { loadText(j) }
    }

    /// The user agreed to what the video needs. The worker downloads it and goes on with the video.
    func agree(_ id: String) { change(id, "job.model") }
    /// Stops that download. The video stays and asks again.
    func disagree(_ id: String) { change(id, "job.model.cancel") }
    private func change(_ id: String, _ method: String) {
        Task {
            do { putJob(Job(try await ask(method, ["videoId": id], with: "state"))); drawNote() } catch { toast(Failure(error).shown.title); await loadJobs() }
        }
    }

    /// The bar takes the place of the download button, or the other way round. What stays moves to its new place. Used like `moving`.
    func settling(_ old: JobParts) -> (JobParts) -> Void {
        guard let center = old.view as? CenterBody else { return { _ in } }
        func place(_ v: NSView) -> NSRect { v.convert(v.bounds, to: nil) }
        let was = [old.flow.map(place), place(center.title), place(center.text), place(old.cancel)]
        return { [self] now in
            guard !Motion.still, let center = now.view as? CenterBody else { return }
            main.layoutSubtreeIfNeeded()
            for (v, from) in zip([now.flow, center.title, center.text, now.cancel] as [NSView?], was) {
                guard let v, let from else { continue }
                let to = place(v)
                v.wantsLayer = true
                let t = CABasicAnimation(keyPath: "transform")
                t.fromValue = CATransform3DMakeTranslation(from.minX - to.minX, to.maxY - from.maxY, 0); t.toValue = CATransform3DIdentity
                t.duration = 0.65; t.timingFunction = CAMediaTimingFunction(controlPoints: 0.3, 0, 0.1, 1)
                v.layer?.add(t, forKey: "move")
            }
            for v in [center.bar].compactMap({ $0 }) + center.buttons where v !== now.cancel { v.appear() }
        }
    }

    /// The centered title, bar and button move to their places on the reading screen, and the thumbnail goes away. Call this before the change, and call the returned closure after it.
    func moving(_ old: JobParts) -> (JobParts) -> Void {
        guard let center = old.view as? CenterBody, let bar = center.bar else { return { _ in } }
        func inWindow(_ v: NSView, _ r: NSRect? = nil) -> NSRect { v.convert(r ?? v.bounds, to: nil) }
        let title = inWindow(center.title, center.title.inkRect()), barRect = inWindow(bar), cancel = inWindow(old.cancel)
        let flow = old.flow, from = flow.map { inWindow($0) }
        return { [self] now in
            guard !Motion.still, let read = now.view as? ReadBody, let newBar = read.bar else { return }
            main.layoutSubtreeIfNeeded(); read.head.layoutSubtreeIfNeeded()
            let curve = CAMediaTimingFunction(controlPoints: 0.3, 0, 0.1, 1), time = 0.65
            // From the old place to the new one. Windows count up from the bottom and views down from the top, so y is flipped
            @MainActor func slide(_ v: NSView, from a: NSRect, to b: NSRect, x: CGFloat = 1, y: CGFloat = 1) {
                v.wantsLayer = true
                let move = CATransform3DMakeTranslation(a.minX - b.minX, b.maxY - a.maxY, 0)
                let t = CABasicAnimation(keyPath: "transform")
                t.fromValue = CATransform3DConcat(CATransform3DMakeScale(x, y, 1), move); t.toValue = CATransform3DIdentity
                t.duration = time; t.timingFunction = curve
                v.layer?.add(t, forKey: "move")
            }
            // The title grows from 17 to 21 points
            slide(read.title, from: title, to: inWindow(read.title, read.title.inkRect()), x: 17.0 / 21, y: 17.0 / 21)
            let nb = inWindow(newBar)
            slide(newBar, from: barRect, to: nb, x: barRect.width / max(nb.width, 1))
            slide(now.cancel, from: cancel, to: inWindow(now.cancel))
            // The video info and the text appear about halfway through
            for v in [read.meta, read.text] + read.next as [NSView] {
                v.wantsLayer = true
                let a = CAKeyframeAnimation(keyPath: "opacity")
                a.values = [0, 0, 1]; a.keyTimes = [0, 0.5, 1]; a.duration = time; a.timingFunctions = [curve, curve]
                v.layer?.add(a, forKey: "rise")
            }
            guard let flow, let from else { return }
            flow.removeFromSuperview()
            flow.frame = root.overlay.convert(from, from: nil)
            root.overlay.addSubview(flow)
            self.floatAway(flow, curve: curve)
        }
    }

    /// The thumbnail floats up a little and fades out.
    private func floatAway(_ flow: Bubbles, curve: CAMediaTimingFunction) {
        flow.layer?.zPosition = 3
        let fade = CABasicAnimation(keyPath: "opacity"); fade.fromValue = 1; fade.toValue = 0
        let rise = CABasicAnimation(keyPath: "transform")
        let w = flow.bounds.width, h = flow.bounds.height
        // Shrink around the center and rise by 24
        var t = CATransform3DMakeTranslation(w * 0.03, h * 0.03 - 24, 0); t = CATransform3DScale(t, 0.94, 0.94, 1)
        rise.fromValue = CATransform3DIdentity; rise.toValue = t
        let group = CAAnimationGroup(); group.animations = [fade, rise]; group.duration = 0.42; group.timingFunction = curve
        group.fillMode = .forwards; group.isRemovedOnCompletion = false
        flow.layer?.add(group, forKey: "leaving")
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.42) { flow.removeFromSuperview(); flow.layer?.removeAllAnimations() }
    }

    func loadText(_ j: Job) {
        guard let mine = jobParts else { return }
        mine.asked += 1
        let turn = mine.asked
        Task {
            guard let r = try? await ask("job.read", ["videoId": j.videoId]), jobParts === mine, turn == mine.asked else { return }
            mine.latest = Para.list(r)
            if !mine.writing { writeOn(mine) }
        }
    }

    /// Writes new text one paragraph at a time, starting the next one after every word of the last has appeared.
    func writeOn(_ mine: JobParts) {
        mine.writing = false
        guard jobParts === mine, let read = mine.view as? ReadBody else { return }
        let paragraphs = mine.latest, atEnd = main.atEnd, text = read.text
        // Leave paragraphs already drawn alone, to keep the reading position and the selection
        let drawn = text.paras
        var same = 0
        while same < drawn.count, same < paragraphs.count, drawn[same] == paragraphs[same] { same += 1 }
        let grown = same < drawn.count && same < paragraphs.count && drawn[same].at == paragraphs[same].at ? drawn[same].text : nil
        text.keep(same)
        let left = Array(paragraphs[same...])
        // If the window can't be seen, write at once without animating. Runs without a visible window (--try) count as seen
        // A window that is covered, or on a display that is off, can't be seen either
        let hidden = !Ticker.offscreen && (NSApp.isHidden || root.window?.isVisible != true || root.window?.isMiniaturized == true || root.window?.occlusionState.contains(.visible) != true)
        if let first = left.first, mine.live, !Motion.still, !hidden {
            let before = grown.map { first.text.hasPrefix($0) ? $0 : "" } ?? ""
            text.append(first)
            // The more paragraphs are waiting, the faster we write
            let takes = text.reveal(before: before, rush: 1 + Double(left.count - 1) / 2, fresh: before.isEmpty)
            mine.writing = true
            DispatchQueue.main.asyncAfter(deadline: .now() + takes + 0.06) { [weak self] in self?.writeOn(mine) }
        } else { left.forEach { text.append($0) } }    // when a running job is opened midway, show the text so far at once
        mine.live = true
        main.relayout()
        if atEnd { main.scrollToEnd() }
    }

    /// Remembers the reading position; the returned closure restores it.
    func place() -> () -> Void {
        let at = main.scrollTop
        var was: (at: Double, y: CGFloat)?
        if let read = main.body as? ReadBody {
            let top = read.text.convert(NSPoint(x: 0, y: at), from: main.page).y
            if let i = read.text.index(at: top), let r = read.text.rect(of: i) { was = (read.text.paras[i].at.rounded(.down), r.minY - top) }
        }
        return { [self] in
            // Restoring the position needs the exact total height
            if at > 0, let text = (main.body as? ReadBody)?.text, text.partial { text.settle(); main.relayout() }
            main.scrollTop = at
            // Times are fractional while transcribing, but the file keeps whole seconds. If the text changed, go to the last paragraph at or before that time
            guard at > 0, let was, let read = main.body as? ReadBody, let i = read.text.paras.lastIndex(where: { $0.at.rounded(.down) <= was.at }), let r = read.text.rect(of: i) else { return }
            let top = read.text.convert(NSPoint(x: 0, y: main.scrollTop), from: main.page).y
            main.scrollTop += (r.minY - top) - was.y
        }
    }

    /// Turns the job on screen into its transcript when it is done, keeping the paragraph being read in the same place.
    func finishJob(_ s: ScriptInfo) async {
        // If it finished while we were asking about stopping it, there is nothing left to ask
        root.sheets.first { $0.stopId == s.videoId }?.close()
        // If the user clicked another transcript meanwhile, that one opens instead
        if let reading, reading.key != s.key { return }
        let back = place()
        await openScript(s)
        if isOpenScript(s.key) { back() }
    }
}
