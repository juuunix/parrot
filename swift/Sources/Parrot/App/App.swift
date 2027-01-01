// How the UI behaves.
// Work macOS has to do goes through Shell.call; work for the worker goes through ask.
import AppKit

@MainActor
final class App {
    // ── State ──
    var library: [ScriptInfo]?                 // the library list, nil until it has been read
    var jobs: [Job] = []                       // jobs in progress, in queue order
    var checks: [Check] = []                   // links added while their video info is still being fetched
    var open: Open?                            // what the main pane shows
    var found: (words: String, scripts: [ScriptInfo])?
    var tries = 0
    var setup: Setup?
    var connection: Connection?
    var home = ""
    var lost = false
    var jobParts: JobParts?
    var searching = 0, opening = 0
    /// The transcript the user clicked and we are still reading. The UI keeps showing the previous one until it is ready.
    var reading: (key: String, since: CFTimeInterval, words: String, para: Int?)?
    /// Which list request this is, and which answer the UI last used. Keeps a late, older answer from replacing a newer list.
    var listAsked = 0, listShown = 0, jobsAsked = 0, jobsShown = 0
    /// How many times events have changed the job list. If it changed after a request was sent, that answer is stale.
    var jobsTurn = 0
    /// Queue moves run one at a time, in order.
    var moves: Task<Void, Never>?
    var setupWaiters: [() -> Void] = []
    /// Rows on the setup screen and in the settings sheet. Both can be up at once, so they are kept here and updated together. Rows no longer in a window are dropped.
    var liveRows: [(view: NSView, draw: () -> Void)] = []
    var settingRows: [() -> Void] { liveRows = liveRows.filter { $0.view.window != nil }; return liveRows.map(\.draw) }
    var wasEdited = false, refused = false
    var drawnOnce = false
    var findTimer: Timer?, toastTimer: Timer?
    /// The new version, if any. `updateWanted` is on from when the user chooses to update until it is done or canceled.
    var update = UpdateInfo(), updateWanted = false, updateOffering = false, updateTold = false, updateAsked = false
    var updateTimer: Timer?
    weak var updateBar: Bar?
    /// The notice about opening a transcript. Cleared when the user picks something else, or it would seem to be about the new pick.
    var waitToast: ToastView?
    var waitTurn = 0
    var copyTimer: Timer?
    var menu: (box: MenuView, button: IconButton, monitor: Any?)?

    private(set) var root: RootView
    var side: SideView { root.side }
    var main: MainView { root.main }
    /// The first screen is fully drawn. Shows the window.
    var onDrawn: () -> Void = {}
    /// Posts a macOS notification that a transcript is ready. Used when the app is not in front.
    var notify: (_ id: String, _ title: String) -> Void = { _, _ in }
    var isSeen: () -> Bool = { true }
    var openURL: (String) -> Void = { _ in }
    var reveal: (String) -> Void = { _ in }
    var copy: (String) -> Void = { _ in }
    var pickFolder: () -> Void = {}
    var openReleases: () -> Void = {}
    var quit: () -> Void = {}
    /// Draws everything again in another language.
    var relabel: () -> Void = {}
    /// The model chosen on the first screen.
    var firstPick: String?
    weak var modelBar: Bar?
    weak var modelGot: Label?

    static var loading: String { L("Loading video · {0}%", "0") }

    init(root: RootView) {
        self.root = root
        // Show placeholders until the list loads for the first time
        side.list.set([.section(L("Library"))] + (0..<4).map { .loading($0) })
        connectRoot()
        Shell.shared.onNews = { [unowned self] name, data in heard(name, data) }
        Shell.shared.onLink = { [unowned self] tries in link(tries) }
    }

    /// Shows everything in a new, empty view, in the language now chosen. Work in progress goes on.
    func move(to new: RootView) {
        closeMenu()
        toastTimer?.invalidate()
        updateOffering = false
        let (link, find) = (side.link.value, side.find.value), canLink = side.link.isEnabled
        root = new
        connectRoot()
        side.link.value = link; side.link.isEnabled = canLink
        side.find.value = find
        search()
        drawLists(); drawMain()
    }

    private func connectRoot() {
        side.link.onInput = { [unowned self] in say("") }
        side.link.onPaste = { [unowned self] in check() }
        side.link.onEnter = { [unowned self] in
            if case .check(let c)? = open, c.asks, c.url == side.link.trimmed { start(c) } else { check() }
        }
        // Search after a 0.2 s pause in typing
        side.find.onInput = { [unowned self] in
            findTimer?.invalidate()
            findTimer = Timer.scheduledTimer(withTimeInterval: 0.2, repeats: false) { _ in MainActor.assumeIsolated { self.search() } }
        }
        side.find.onEscape = { [unowned self] in side.find.value = ""; search(); return true }
        side.gear.onPress = { [unowned self] in openSettings() }
        side.list.onOpen = { [unowned self] row in
            switch row {
            case .job(let j, _, _): openJob(j.videoId)
            case .check(let c, _, _): openCheck(c)
            case .library(let s, _): Task { await openScript(s) }
            case .found(let s, _, let words): Task { await openScript(s, words: words, para: s.hits.first?.para) }
            default: break
            }
        }
        side.list.onMove = { [unowned self] id, before in moveJob(id, before: before) }
        side.list.onNudge = { [unowned self] id, step in nudge(id, step) }
        side.list.onRedraw = { [unowned self] in drawLists() }
        root.onFold = { [unowned self] in foldSide(!root.folded) }
        root.fold(false, animated: false)
    }

    func ask(_ method: String, _ params: Obj = [:]) async throws -> Obj { try await Shell.shared.askObj(method, params) }
    /// For answers that must contain `key`. An answer without it counts as a failure, since using it would leave an empty screen or list.
    func ask(_ method: String, _ params: Obj = [:], with key: String) async throws -> Obj {
        let r = try await ask(method, params)
        if r[key] == nil { throw Failure(["code": "empty"]) }
        return r
    }

    // ── From the Mac app ──

    /// The connection to the worker. tries is the current attempt number, or 0 once connected.
    func link(_ tries: Int) {
        let back = self.tries > 0 && tries == 0
        self.tries = tries
        drawTop()
        if tries == 0 && (back || library == nil) {
            Task { await loadAll() }
        }
    }

    private func loadAll() async {
        async let a: () = loadSetup(), b: () = loadLibrary(), c: () = loadJobs()
        _ = await (a, b, c)
        firstDrawn()
        // Without the first data the UI would stay blank. If the connection is alive, ask again shortly
        var missing: Bool { tries == 0 && (library == nil || setup == nil) }
        guard missing else { return }
        try? await Task.sleep(nanoseconds: 1_000_000_000)
        if missing { await loadAll() }
    }

    /// A new YouTube link on the clipboard. At launch we check the video right away; on returning to the app we only fill in the field.
    func copied(_ url: String, first: Bool) {
        side.link.value = url
        // Right after launch we don't know yet whether the model is there, so wait until we do
        whenSetupKnown { [self] in
            if side.link.value != url || (first && open != nil) { return }
            // The link field is disabled until the model is downloaded. Just leave the link in it
            if !side.link.isEnabled { return }
            // If the sidebar is folded the user is reading, so only show a toast
            if root.folded {
                toast(L("You copied a YouTube link."), L("View video")) { self.check(asks: true) }
                return
            }
            // Put the cursor there so Enter can check and start it
            side.link.focus()
            if first { check(asks: true); return }
            say(L("This is the link you copied. Press Enter to transcribe it."))
        }
    }

    private func whenSetupKnown(_ act: @escaping () -> Void) { if setup != nil { act() } else { setupWaiters.append(act) } }

    /// The user clicked a macOS notification.
    func openId(_ id: String) {
        Task {
            if !(library?.contains { $0.videoId == id } ?? false) { await loadLibrary() }
            if let s = library?.first(where: { $0.videoId == id }) { await openScript(s) } else if job(id) != nil { openJob(id) }
        }
    }

    /// The folder picked in the open panel.
    func picked(_ path: String) { if !path.isEmpty { changeLibrary(path) } }

    // ── Events from the worker ──
    private func heard(_ name: String, _ data: Any?) {
        let o = data as? Obj ?? [:]
        switch name {
        case "setup.changed": putSetup(Setup(o))
        case "update.changed": putUpdate(UpdateInfo(o))
        case "library.changed":
            Task { await loadLibrary() }
            refreshThumbs()
        case "job.changed":
            if o.str("state") == "stopped" { dropped(o.str("videoId") ?? "") } else { putJob(Job(o)) }
            drawNote()
        case "job.failed":
            putJob(Job(o)); drawNote()
            Task { await loadJobs() }
        case "job.done":
            let s = ScriptInfo(o)
            guard let id = s.videoId else { Task { await loadJobs() }; return }
            let watching = openKey == id
            removeJob(id)
            drawLists(); drawNote()
            if isOpenJob(id) { Task { await finishJob(s) } }
            tellDone(id, s.title, watching: watching)
            Task { await loadJobs() }
        default: break
        }
    }

    /// Says that a transcript is ready. If the user was watching that video, the screen changing is enough.
    private func tellDone(_ id: String, _ title: String, watching: Bool) {
        if !isSeen() { notify(id, title); return }
        if !watching { toast(L("Transcript ready · {0}", title), L("View")) { self.openId(id) } }
    }

    func job(_ id: String) -> Job? { jobs.first { $0.videoId == id } }
    func removeJob(_ id: String) { jobs.removeAll { $0.videoId == id }; jobsTurn += 1 }

    private var openKey: String? {
        switch open { case .script(let o)?: return o.key; case .job(let o)?: return o.key; default: return nil }
    }
    func isOpenJob(_ id: String) -> Bool { if case .job(let o)? = open { return o.key == id }; return false }
    func isOpenScript(_ key: String) -> Bool { if case .script(let o)? = open { return o.key == key }; return false }
    func isOpenCheck(_ c: Check) -> Bool { if case .check(let o)? = open { return o === c }; return false }
    /// The user is looking at this check and has not clicked another transcript. Only then may the screen change by itself.
    func watches(_ c: Check) -> Bool { isOpenCheck(c) && reading == nil }
    /// The user picked something else. The transcript being read is dropped even if it arrives later.
    func leave() { opening += 1; reading = nil; endWait() }
    var openIsJob: Bool { if case .job? = open { return true }; return false }

    /// The message right below the link field.
    func say(_ text: String, bad: Bool = false) { side.say(text, bad: bad) }

    // ── Main pane ──
    func center(_ title: String?, _ text: String?) -> CenterBody {
        let b = CenterBody()
        b.setTitle(title.flatMap { $0.isEmpty ? nil : $0 }); b.setText(text.flatMap { $0.isEmpty ? nil : $0 })
        b.build()
        return b
    }

    func drawMain() {
        closeMenu()
        drawTop()
        // With nothing to read, the user has to pick from the sidebar
        if open == nil { foldSide(false) }
        jobParts = nil
        var body: (any Body)?
        var shown: Job?
        if case .job(let o)? = open { shown = job(o.key) }
        switch open {
        case .script(let o)?: body = scriptView(o)
        case .check(let c)?: body = checkView(c)
        case .refused(let f)?: body = center(f.shown.title, f.shown.hint)
        case .job(let o)? where shown != nil: body = jobView(shown!, o)
        case .gone?: body = center("", L("This transcript is no longer in your library. Check the Trash."))
        default:
            if let v = setup, !v.ready { body = setupView() }
            else if library?.isEmpty == true && jobs.isEmpty && !lost { body = center(L("Ready for your first transcript?"), L("Copy a video link from YouTube and paste it in the box at the top left.")) }
            else if library != nil { body = center("", L("Choose a transcript.")) }
        }
        (body as? ReadBody)?.inset = main.sidePad
        main.show(body)
        if let parts = jobParts, parts.reading, let shown { loadText(shown) }
    }

    // ── Folding the sidebar. It is always open at launch, since the user has to pick a video ──
    func foldSide(_ yes: Bool) {
        guard yes != root.folded else { return }
        root.fold(yes, animated: true)
        (main.body as? ReadBody)?.inset = main.sidePad
    }

    func focusFind() {
        if !side.find.isEnabled { return }
        foldSide(false)
        side.find.focus()
        side.find.input.currentEditor()?.selectAll(nil)
    }

    #if !INSTALLED
    /// (dev) Opens the screen of a running job, to try text on it.
    func tryOpenJob(_ id: String) { openJob(id) }
    func tryUndo(_ text: String) { toastTimed(text, L("Undo")) {} }
    func tryKnown(_ s: ScriptInfo) async { await openKnown(s, L("This video is already transcribed.")) }
    func tryAskStop() { askStop("없는 영상") }
    func tryAskRedo() { if let s = library?.last { askRedo(s) } }
    func tryWrite(_ paras: [Para]) { guard let parts = jobParts else { return }; parts.latest = paras; if !parts.writing { writeOn(parts) } }
    #endif

}
