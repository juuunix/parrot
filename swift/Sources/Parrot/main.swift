// The Mac app. Draws the UI in one window and leaves files and the worker to Rust (crates/shell).
//   Parrot                             opens the app
//   Parrot --try <steps.txt> <out.png> (dev) runs the steps in an invisible window, then saves the screen as an image
import AppKit
import ImageIO
@preconcurrency import UserNotifications

/// When the program started. Used to measure how long the first screen takes.
let launchedAt = ProcessInfo.processInfo.systemUptime

// Set up the paths, and in dev builds the guard against writing outside .dev/. Must come before any other macOS API
if let error = Shell.open() { FileHandle.standardError.write(Data((error + "\n").utf8)); exit(1) }

@MainActor
final class Delegate: NSObject, NSApplicationDelegate, NSWindowDelegate, UNUserNotificationCenterDelegate {
    var window: NSWindow!
    var root: RootView!
    var app: App!
    #if INSTALLED
    var trying: [String]? { nil }
    #else
    var trying: [String]?
    #endif
    private var ready = false, clicked: String?
    private let paths = Shell.call("paths")
    #if INSTALLED
    private var board: NSPasteboard { .general }
    #else
    private var board: NSPasteboard { trying == nil ? .general : tryBoard }
    private let tryBoard = NSPasteboard.withUniqueName()
    private var pretendFront = true
    #endif
    private var keys: Any?, presses: Any?

    func applicationDidFinishLaunching(_ n: Notification) {
        if let font = paths.str("font") { Fonts.load(URL(fileURLWithPath: font)) }
        readThumbs(in: URL(fileURLWithPath: paths.str("data") ?? "/").appendingPathComponent("thumbs"))
        // A notification click may have launched the app, so be ready for it right away
        if trying == nil, Bundle.main.bundleIdentifier != nil { UNUserNotificationCenter.current().delegate = self }

        makeWindow()
        makeApp()
        watchEvents()

        // Keep the window transparent until the first screen is drawn. If drawing fails, it must still appear
        window.alphaValue = 0
        if trying != nil {
            // macOS stops drawing when no window is on screen, so put the transparent window at the very back
            window.ignoresMouseEvents = true
            window.orderBack(nil)
        } else {
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in self?.unveil() }
            show()
        }
        // Start with nothing focused. macOS focuses the first text field when it shows the window
        window.makeFirstResponder(nil)
        Shell.shared.start()
        ready = true
        app.watchUpdates()
        if let id = clicked { clicked = nil; noticeClicked(id) } else { lookAtCopied(first: true) }
        #if !INSTALLED
        if let steps = trying { Task { await Try(delegate: self).run(steps) } }
        #endif
    }

    /// Sets how thumbnails are read. The small ones in the list are downsampled and cached, so a large library uses little memory.
    private func readThumbs(in folder: URL) {
        let cache = NSCache<NSString, CGImage>()
        cache.countLimit = 300
        Thumb.image = { id, pixels in
            let key = "\(id)/\(Int(pixels))" as NSString
            if let hit = cache.object(forKey: key) { return hit }
            // Accept only a video ID, so that nothing else can be used to read another file
            guard id.range(of: "\\A[A-Za-z0-9_-]{11}\\z", options: .regularExpression) != nil,
                  let source = CGImageSourceCreateWithURL(folder.appendingPathComponent("\(id).jpg") as CFURL, nil) else { return nil }
            let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceThumbnailMaxPixelSize: pixels, kCGImageSourceShouldCacheImmediately: true]
            guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
            if pixels <= 200 { cache.setObject(image, forKey: key) }
            return image
        }
        Bubbles.thumbURL = { id in
            let file = folder.appendingPathComponent("\(id).jpg")
            return FileManager.default.fileExists(atPath: file.path) ? file : nil
        }
    }

    private func makeWindow() {
        let style: NSWindow.StyleMask = [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView]
        window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1080, height: 680), styleMask: style, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.title = "Parrot"
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.isRestorable = false
        window.minSize = NSSize(width: 860, height: 560)
        // There is only a light theme
        window.appearance = NSAppearance(named: .aqua)
        window.center()
        if let r = lastWindow() { window.setFrame(r, display: false) }
        root = RootView()
        window.contentView = root
        window.delegate = self
        // Keep the Tab order intact when the list is redrawn
        window.autorecalculatesKeyViewLoop = true
        // Start with nothing focused
        window.initialFirstResponder = nil
        window.makeFirstResponder(nil)
        addGlass()
    }

    private func addGlass() {
        #if !INSTALLED
        if ProcessInfo.processInfo.environment["YTS_NO_GLASS"] != nil { return }
        #endif
        root.installGlass()
    }

    /// Makes the whole UI again, because its text is set when it is made. What was open stays open.
    private func relabel() {
        let old = app!
        old.updateTimer?.invalidate(); old.toastTimer?.invalidate(); old.updateOffering = false
        root = RootView()
        window.contentView = root
        addGlass()
        makeApp()
        NSApp.mainMenu = makeMenu()
        app.library = old.library; app.jobs = old.jobs; app.setup = old.setup; app.connection = old.connection; app.open = old.open; app.tries = old.tries; app.lost = old.lost
        app.update = old.update; app.updateWanted = old.updateWanted; app.drawnOnce = true
        app.side.link.value = old.side.link.value; app.side.link.isEnabled = old.side.link.isEnabled
        app.side.find.value = old.side.find.value; app.search()
        app.drawLists(); app.drawMain()
        window.makeFirstResponder(nil)
        app.openSettings()
        app.watchUpdates()
        Task { await app.loadJobs(); await app.loadLibrary() }
    }

    /// Connects what the UI asks macOS to do.
    private func makeApp() {
        app = App(root: root)
        app.home = paths.str("home") ?? ""
        app.openURL = { [unowned self] url in
            guard url.hasPrefix("https://www.youtube.com/watch?v=") else { return }
            #if !INSTALLED
            if trying != nil { print("브라우저에서 열기: \(url)"); return }
            #endif
            if let u = URL(string: url) { NSWorkspace.shared.open(u) }
        }
        app.reveal = { [unowned self] path in
            #if !INSTALLED
            if trying != nil { print("Finder에서 보기: \(path)"); return }
            #endif
            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
        }
        app.copy = { [unowned self] text in
            #if !INSTALLED
            if trying != nil { print("복사: \(text.prefix(200))") }
            #endif
            board.clearContents(); board.setString(text, forType: .string)
        }
        app.openReleases = { [unowned self] in
            #if !INSTALLED
            if trying != nil { print("받는 곳 열기"); return }
            #endif
            if let u = URL(string: "https://github.com/juuunix/parrot/releases/latest") { NSWorkspace.shared.open(u) }
        }
        app.quit = { [unowned self] in
            #if !INSTALLED
            if trying != nil { print("앱 끄기"); return }
            #endif
            NSApp.terminate(nil)
        }
        app.pickFolder = { [unowned self] in pickFolder() }
        app.isSeen = { [unowned self] in
            #if !INSTALLED
            if trying != nil { return pretendFront }
            #endif
            return NSApp.isActive && window.isVisible && !window.isMiniaturized
        }
        app.notify = { [unowned self] id, title in
            #if !INSTALLED
            if trying != nil { print("맥 알림: 스크립트가 준비되었습니다 / \(title)"); return }
            #endif
            send(id, L("Transcript ready"), title)
        }
        app.onDrawn = { [unowned self] in unveil() }
        // Not while the choice is still being handled by the view that goes away
        app.relabel = { [unowned self] in DispatchQueue.main.async { self.relabel() } }
    }

    private func watchEvents() {
        // Shortcuts: ⌘F goes to the search field, ⌃⌘S folds the sidebar
        keys = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [unowned self] e in
            // Keys sent to a window macOS opened, such as the folder panel, belong to that window
            guard e.window === window else { return e }
            let mods = e.modifierFlags.intersection([.command, .control, .option])
            // While a sheet is up, the keyboard stays inside the top one and never reaches the UI behind it
            if let top = root.sheets.last {
                let inside = (window.firstResponder as? NSView)?.isDescendant(of: top) ?? false
                if !inside { window.makeFirstResponder(top) }
                if mods == .command, e.keyCode == Key.f { app.foldSide(false); return nil }
            }
            if mods == .command, e.keyCode == Key.f { app.focusFind(); return nil }
            if mods == [.command, .control], e.keyCode == Key.s { app.foldSide(!root.folded); return nil }
            return e
        }

        // New views get their frames only at the next screen update. A press or release before then would hit the wrong view, so lay out first
        presses = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .leftMouseUp]) { [unowned self] e in
            if e.window === window { root.layoutSubtreeIfNeeded() }
            return e
        }
    }

    /// Shows the window that was kept transparent.
    private func unveil() { if trying == nil { window.alphaValue = 1 } }

    private func show() { window.makeKeyAndOrderFront(nil); NSApp.activate() }

    func applicationDidBecomeActive(_ n: Notification) { Shell.shared.front(true); if ready { lookAtCopied(first: false) } }
    func applicationDidResignActive(_ n: Notification) { Shell.shared.front(false) }
    // Closing the window leaves the app running, so transcription goes on
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows visible: Bool) -> Bool { if !visible { show() }; return true }
    func applicationWillTerminate(_ n: Notification) { rememberWindow() }
    func windowWillClose(_ n: Notification) { rememberWindow() }
    func windowWillReturnFieldEditor(_ sender: NSWindow, to client: Any?) -> Any? { client is PasteField || client is RenameField ? FieldEditor.shared : nil }

    private func lastWindow() -> NSRect? {
        guard trying == nil, let n = Shell.call("setting.get", ["name": "window"])["value"] as? [Double], n.count == 4 else { return nil }
        let rect = NSRect(x: n[0], y: n[1], width: max(n[2], 860), height: max(n[3], 560))
        // The monitor used last time may be gone. Restore the frame only if the top of the window would be visible
        let top = NSPoint(x: rect.midX, y: rect.maxY - 20)
        return NSScreen.screens.contains { $0.visibleFrame.contains(top) } ? rect : nil
    }
    private func rememberWindow() {
        guard trying == nil, let f = window?.frame else { return }
        Shell.call("setting.set", ["name": "window", "value": [f.origin.x, f.origin.y, f.width, f.height]])
    }

    // ── YouTube link on the clipboard. First detect whether it is a link, in a way that doesn't prompt the user, and read it only if so ──
    func lookAtCopied(first: Bool) {
        let board = self.board
        Task { @MainActor in
            guard let found = try? await board.detectedPatterns(for: [\.probableWebURL]), !found.isEmpty, let text = board.string(forType: .string) else { return }
            // We get a value only if the text is a single YouTube link that was never filled in before
            if let short = Shell.call("copied", ["text": text]).str("short") { app.copied(short, first: first) }
        }
    }

    /// Opens the folder panel and tells the app what was picked.
    private func pickFolder() {
        #if !INSTALLED
        if trying != nil { return }
        #endif
        let panel = NSOpenPanel()
        panel.canChooseFiles = false; panel.canChooseDirectories = true; panel.canCreateDirectories = true
        panel.prompt = L("Choose"); panel.message = L("Choose a folder for your transcripts.")
        panel.beginSheetModal(for: window) { [weak self] done in if done == .OK, let path = panel.url?.path { self?.app.picked(path) } }
    }
    #if !INSTALLED
    func tryPick(_ path: String) { app.picked(path) }
    func tryCopy(_ text: String, first: Bool) { tryBoard.clearContents(); tryBoard.setString(text, forType: .string); lookAtCopied(first: first) }
    func tryFront(_ yes: Bool) { pretendFront = yes }
    #endif

    // ── macOS notifications. Only available when running from an app bundle ──
    /// The first call makes macOS ask for permission. Without it, nothing happens.
    private func send(_ id: String, _ title: String, _ body: String) {
        guard Bundle.main.bundleIdentifier != nil else { return }
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: .alert) { granted, _ in
            guard granted else { return }
            let content = UNMutableNotificationContent()
            content.title = title; content.body = body
            center.add(UNNotificationRequest(identifier: id, content: content, trigger: nil))
        }
    }
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let id = response.notification.request.identifier
        await MainActor.run { noticeClicked(id) }
    }
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent n: UNNotification) async -> UNNotificationPresentationOptions { [.banner, .list] }

    func noticeClicked(_ id: String) {
        if !ready { clicked = id; return }
        show()
        app.openId(id)
    }
}

/// The menu bar. Shortcuts such as copy and paste only work if the menu has them.
@MainActor
func makeMenu() -> NSMenu {
    let bar = NSMenu()
    func add(_ title: String, _ items: [(String, Selector?, String)]) -> NSMenu {
        let menu = NSMenu(title: title)
        for (name, act, key) in items {
            if name.isEmpty { menu.addItem(.separator()); continue }
            let item = NSMenuItem(title: name, action: act, keyEquivalent: key)
            if name == L("Hide Others") { item.keyEquivalentModifierMask = [.command, .option] }
            menu.addItem(item)
        }
        let holder = NSMenuItem()
        holder.submenu = menu
        bar.addItem(holder)
        return menu
    }
    _ = add("Parrot", [(L("About Parrot"), #selector(NSApplication.orderFrontStandardAboutPanel(_:)), ""), ("", nil, ""),
                       (L("Hide Parrot"), #selector(NSApplication.hide(_:)), "h"), (L("Hide Others"), #selector(NSApplication.hideOtherApplications(_:)), "h"), (L("Show All"), #selector(NSApplication.unhideAllApplications(_:)), ""), ("", nil, ""),
                       (L("Quit Parrot"), #selector(NSApplication.terminate(_:)), "q")])
    _ = add(L("Edit"), [(L("Undo", in: "menu"), Selector(("undo:")), "z"), (L("Redo"), Selector(("redo:")), "Z"), ("", nil, ""),
                     (L("Cut"), #selector(NSText.cut(_:)), "x"), (L("Copy"), #selector(NSText.copy(_:)), "c"), (L("Paste"), #selector(NSText.paste(_:)), "v"), (L("Select All"), #selector(NSText.selectAll(_:)), "a")])
    NSApp.windowsMenu = add(L("Window"), [(L("Minimize"), #selector(NSWindow.performMiniaturize(_:)), "m"), (L("Zoom"), #selector(NSWindow.performZoom(_:)), ""), (L("Close Window"), #selector(NSWindow.performClose(_:)), "w")])
    return bar
}

MainActor.assumeIsolated {
    let delegate = Delegate()
    let arguments = Array(CommandLine.arguments.dropFirst())
    #if !INSTALLED
    if arguments.count == 3, arguments[0] == "--try", let text = try? String(contentsOfFile: arguments[1], encoding: .utf8) {
        delegate.trying = text.split(separator: "\n").map(String.init) + ["shot " + arguments[2]]
        Ticker.offscreen = true
        // Write out each line at once, since whoever runs this times things by when lines arrive
        setvbuf(stdout, nil, _IOLBF, 0)
    }
    #endif
    #if INSTALLED
    let application = NSApplication.shared
    #else
    let application = delegate.trying == nil ? NSApplication.shared : TryApplication.shared
    #endif
    application.setActivationPolicy(delegate.trying != nil ? .prohibited : .regular)
    application.mainMenu = makeMenu()
    application.delegate = delegate
    application.run()
}
