// The sidebar list. Loads and draws search results, jobs in progress and the library; reorders the queue, cancels jobs and undoes that.
import AppKit

extension App {
    // ── Search ──
    func search() {
        let words = side.find.trimmed, before = found?.words
        searching += 1
        let mine = searching
        if words.isEmpty { if found != nil { found = nil; drawLists() }; return }
        Task {
            guard let answer = try? await ask("script.search", ["query": words, "places": 1]), mine == searching else { return }
            found = (words, answer.list("scripts").map(ScriptInfo.init))
            drawLists()
            if words != before { side.list.scrollToTop() }
        }
    }

    // ── In progress ──
    /// How many videos come before this one.
    func aheadOf(_ j: Job) -> Int { jobs.filter { $0.state != "failed" && $0.need == nil && $0.order < j.order }.count }
    func aheadOfCheck(_ c: Check) -> Int { jobs.filter { $0.state != "failed" && $0.need == nil }.count + (checks.firstIndex { $0 === c } ?? 0) }
    func stateText(_ j: Job) -> String {
        if j.state == "failed" { return L("Failed") }
        if j.need != nil { return j.asks ? L("Model download needed") : L("Downloading model") }
        if j.retrying { return L("Trying again") }
        if j.state == "downloading" { return L("Loading video · {0}%", "\(Int((j.progress * 100).rounded(.down)))") }
        if j.state == "transcribing" { return L("Transcribing · {0}%", "\(Int(j.percent.rounded(.down)))") }
        return aheadOf(j) > 0 ? L("Waiting") : App.loading
    }

    // ── Cancel and undo ──
    /// Once text is coming out there is something to lose, so ask first.
    func askStop(_ id: String) {
        let box = root.sheet(L("Stop transcribing"))
        box.stopId = id
        box.title(L("Stop transcribing?")); box.text(L("What’s been transcribed so far won’t be saved."))
        box.row([Button(L("Keep going"), size: .sheet) { box.close() }, Button(L("Stop transcribing"), kind: .primary, size: .sheet) { box.close(); self.dropJob(id, sure: true) }])
    }

    /// sure means the user was already asked. Then just say it is done, without an undo.
    func dropJob(_ id: String, sure: Bool = false) {
        guard let j = job(id) else { return }
        Task {
            do { _ = try await Shell.shared.ask("job.stop", ["videoId": id]) } catch {
                // If it is already gone from the list, that is as good as removed
                let e = Failure(error)
                if e.code != "E-13" { toast(e.shown.title); return }
            }
            dropped(id)
            drawNote()
            if sure { toast(L("Transcription stopped.")); return }
            toastTimed(j.state == "failed" ? L("Removed.") : L("Transcription stopped."), L("Undo")) {
                Task {
                    do {
                        var p: Obj = ["videoId": id]
                        if let l = j.language { p["language"] = l }
                        if j.redo, !j.asks, let m = j.model { p["model"] = m }
                        let made = try await self.ask(j.redo ? "script.redo" : "job.add", p)
                        // It may have been finished elsewhere in the meantime
                        if made.str("state") == "done" { await self.openScript(ScriptInfo(made.obj("video") ?? [:])); return }
                        self.putJob(Job(made.obj("video") ?? [:]))
                        self.drawNote()
                    } catch { self.toast(Failure(error).shown.title) }
                }
            }
        }
    }

    func dropped(_ id: String) {
        removeJob(id)
        if isOpenJob(id) { open = nil; drawMain() } else if openIsJob { drawWaiting() }
        drawLists()
    }

    // ── Reordering the queue ──
    func moveJob(_ id: String, before: String?) { inTurn { await self.move(id, before: before) } }

    /// When moves come quickly, each waits for the one before, so that it picks its place from the updated order.
    private func inTurn(_ act: @escaping @MainActor () async -> Void) {
        let last = moves
        moves = Task { await last?.value; await act() }
    }

    func move(_ id: String, before: String?) async {
        var p: Obj = ["videoId": id]
        if let before { p["before"] = before }
        guard let list = try? await Shell.shared.ask("job.move", p) as? [Any] else { await loadJobs(); return }
        jobs = list.compactMap { ($0 as? Obj).map(Job.init) }; jobsTurn += 1
        drawLists()
        if openIsJob { drawWaiting() }
    }

    func nudge(_ id: String, _ step: Int) {
        inTurn { [self] in
            let ids = jobs.filter { $0.state == "waiting" }.map(\.videoId)
            guard let at = ids.firstIndex(of: id) else { return }
            let to = at + step
            if to < 0 || to >= ids.count { return }
            await move(id, before: step < 0 ? ids[to] : (to + 1 < ids.count ? ids[to + 1] : nil))
        }
    }

    func loadJobs() async {
        var list: [Any] = []
        // If a video finished or was removed while we waited, the answer still has it. Ask again
        for _ in 0..<3 {
            jobsAsked += 1
            let mine = jobsAsked, turn = jobsTurn
            guard let answer = try? await Shell.shared.ask("job.list") as? [Any], mine > jobsShown else { return }
            list = answer; jobsShown = mine
            if turn == jobsTurn { break }
        }
        jobs = list.compactMap { ($0 as? Obj).map(Job.init) }
        drawLists(); drawNote()
        guard case .job(let o)? = open else { return }
        if job(o.key) != nil { drawJob() } else { drawMain() }
    }

    /// Puts in one changed job. If only the progress changed, only that row is updated.
    func putJob(_ j: Job) {
        if let at = jobs.firstIndex(where: { $0.videoId == j.videoId }) {
            if jobs[at].state != j.state { jobsTurn += 1 }
            jobs[at] = j
        } else { jobs.append(j); jobsTurn += 1 }
        jobs.sort { $0.order < $1.order }
        // Search results contain no jobs. Redrawing them on every event would remove the button being pressed
        if !side.list.update(j, status: stateText(j)) && found == nil { drawLists() }
        if isOpenJob(j.videoId) { drawJob() } else if openIsJob { drawWaiting() }
    }

    func drawLists() {
        // Disable the search field when there is nothing to search
        side.find.isEnabled = !(library?.isEmpty ?? true) || !side.find.value.isEmpty
        // Leave the list alone during a drag; it is redrawn on drop
        guard let library, !side.list.dragging else { return }
        var rows: [Row] = [], empty = ""
        if let found {
            if found.scripts.isEmpty { rows = [.hint(L("No videos mention “{0}”. Try another word.", found.words))] }
            else { rows = [.section(found.scripts.count == 1 ? L("1 video found") : L("{0} videos found", "\(found.scripts.count)"))] + found.scripts.map { .found($0, on: isOpenScript($0.key), words: found.words) } }
        } else {
            if !jobs.isEmpty || !checks.isEmpty {
                rows.append(.section(L("In progress")))
                rows += jobs.map { .job($0, on: isOpenJob($0.videoId), status: stateText($0)) }
                rows += checks.map { .check($0, on: isOpenCheck($0), status: aheadOfCheck($0) > 0 ? L("Waiting") : App.loading) }
            }
            if !library.isEmpty { rows.append(.section(L("Library"))); rows += library.map { .library($0, on: isOpenScript($0.key)) } }
            else if jobs.isEmpty && checks.isEmpty && !lost { rows.append(.section(L("Library"))); empty = L("No transcripts yet.") }
        }
        side.list.emptyText = empty
        side.list.set(rows)
    }

    /// Shows the window once the first screen is fully drawn.
    func firstDrawn() { if !drawnOnce { drawnOnce = true; onDrawn() } }

    func loadLibrary() async {
        var lost = true, scripts: [ScriptInfo] = []
        listAsked += 1
        let mine = listAsked
        do {
            let r = try await ask("script.list", with: "scripts")
            lost = r.flag("lost"); scripts = r.list("scripts").map(ScriptInfo.init)
        } catch {
            // No folder means an empty list. For any other reason, keep what is shown
            if Failure(error).reason != "no-library" { return }
        }
        if mine < listShown { return }
        listShown = mine
        library = scripts
        if self.lost != lost { self.lost = lost; drawTop() }
        // If the folder is gone there is nothing to search, so clear the results. Search again when it is back
        if found != nil { if lost && scripts.isEmpty { found?.scripts = [] } else { search() } }
        drawLists()
        if open == nil { drawMain(); return }
        guard case .script(let reading)? = open else { return }
        // Follow the open transcript if it was changed or deleted outside the app
        guard let now = scripts.first(where: { $0.key == reading.key }) else {
            // If the library folder can't be found, keep the open transcript
            if !lost { open = .gone; drawLists(); drawMain() }
            return
        }
        // Don't redraw while the title is being edited. It is read again when editing ends
        if (main.body as? ReadBody)?.editor != nil { return }
        if now.modified != reading.script.info.modified || now.path != reading.script.info.path { await openScript(now, stay: true) }
    }
}
