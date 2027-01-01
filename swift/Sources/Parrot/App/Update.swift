// Updating the app: when to look for a new version, what to ask the user, and when it is fine to restart.
// Downloading and swapping happen in crates/shell/src/update.rs.
import AppKit

/// Same shape as view in crates/shell/src/update.rs.
struct UpdateInfo {
    var state = "idle", mine = "", version = "", size = 1.0, got = 0.0, why = ""
    init() {}
    init(_ o: Obj) {
        state = o.str("state") ?? "idle"; mine = o.str("mine") ?? ""; version = o.str("version") ?? ""
        size = max(1, o.num("size") ?? 1); got = o.num("got") ?? 0; why = o.str("why") ?? ""
    }
    /// There is a new version the user can choose to install.
    var waits: Bool { state == "new" || state == "got" }
}

extension App {
    private static let day = 86_400.0

    /// Starts looking once a day. Call it once at launch.
    func watchUpdates() {
        update.mine = Shell.call("paths").str("version") ?? ""
        if let from = Shell.call("setting.get", ["name": "update.from"]).str("value") {
            Shell.call("setting.set", ["name": "update.from", "value": NSNull()])
            if from != update.mine { toast(L("Updated · Parrot {0}", update.mine)) }
        }
        #if !INSTALLED
        // Development builds never ask the real release page
        if ProcessInfo.processInfo.environment["YTS_UPDATE"] == nil { return }
        #endif
        lookIfDue()
        updateTimer = Timer.scheduledTimer(withTimeInterval: 3600, repeats: true) { [weak self] _ in MainActor.assumeIsolated { self?.lookIfDue() } }
    }

    private func lookIfDue() {
        let last = Shell.call("setting.get", ["name": "update.looked"]).num("value") ?? 0
        if abs(Date().timeIntervalSince1970 - last) >= App.day { Shell.call("update.look") }
    }

    func putUpdate(_ v: UpdateInfo) {
        let before = update
        update = v
        // Only the user's own check says that it failed. The daily one just tries again later
        if v.why == "look", !updateAsked { update.why = "" }
        if v.state != "looking" { updateAsked = false }
        // While downloading, only the bar moves. Redrawing the row would replace the button under the mouse
        if before.state == "getting", v.state == "getting" { updateBar?.value = v.got / v.size; return }
        if before.state == "looking", v.why.isEmpty { Shell.call("setting.set", ["name": "update.looked", "value": Date().timeIntervalSince1970]) }
        if !v.why.isEmpty { updateWanted = false }
        settingRows.forEach { $0() }
        switch v.state {
        case "new" where before.state == "looking" && v.why.isEmpty: offerUpdate()
        case "new" where before.state != "looking" && !v.why.isEmpty && !inSettings: toast(updateTrouble ?? "")
        case "getting" where !inSettings: toast(L("Downloading the new version."), L("Cancel"), stay: true) { self.cancelUpdate() }
        case "got": updateTold = false; swapWhenFree()
        case "swapping" where !inSettings: toast(L("Updating. Parrot will reopen shortly."), stay: true)
        case "swapped":
            Shell.call("setting.set", ["name": "update.from", "value": v.mine])
            quit()
        default: break
        }
    }

    var inSettings: Bool { root.sheets.contains { $0.name == L("Settings") } }
    private var transcribing: Bool { jobs.contains { $0.state != "failed" && !$0.asks } }

    /// Asks about the new version, once nothing else is going on. A toast that takes its place doesn't end the question.
    private func offerUpdate() {
        guard update.waits, !updateWanted, !updateOffering, Shell.call("setting.get", ["name": "update.later"]).str("value") != update.version else { return }
        updateOffering = true
        func ask() {
            guard update.waits, !updateWanted, updateOffering else { updateOffering = false; return }
            if !transcribing, !root.hasToast, root.sheets.isEmpty {
                let version = update.version
                let box = ToastView(L("Parrot {0} is available.", version), label: L("Update", in: "app"), ring: false, act: { [unowned self] in startUpdate() }, second: (L("Later"), { [unowned self] in
                    updateOffering = false
                    Shell.call("setting.set", ["name": "update.later", "value": version])
                })) { [unowned self] in root.showToast(nil) }
                toastTimer?.invalidate()
                root.showToast(box)
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 3) { MainActor.assumeIsolated { ask() } }
        }
        ask()
    }

    func startUpdate() {
        updateWanted = true; updateOffering = false
        if update.state == "got" { updateTold = false; settingRows.forEach { $0() }; swapWhenFree() } else { Shell.call("update.get") }
    }

    func cancelUpdate() {
        updateWanted = false
        if update.state == "getting" { Shell.call("update.stop"); root.showToast(nil) }
        settingRows.forEach { $0() }
    }

    /// Restarting now would interrupt something.
    private var isBusy: Bool {
        // Without the worker, the lists here say nothing, and the update may be what fixes it
        if tries > 3 { return false }
        let writing = (root.window?.firstResponder as? NSTextView)?.delegate is RenameField
        return library == nil || transcribing || setup?.state == "downloading" || writing || root.window?.attachedSheet != nil || root.sheets.contains { $0.name != L("Settings") }
    }

    private func swapWhenFree() {
        guard updateWanted, update.state == "got" else { return }
        if !isBusy { Shell.call("update.swap", ["front": isSeen()]); return }
        if !updateTold {
            updateTold = true
            if !inSettings { toast(updateWait, L("Cancel")) { self.cancelUpdate() } }
            settingRows.forEach { $0() }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in MainActor.assumeIsolated { self?.swapWhenFree() } }
    }

    private var updateWait: String { transcribing ? L("Parrot will update when transcription is done.") : L("Parrot will update when it’s done with this.") }

    private var updateTrouble: String? {
        switch update.why {
        case "": return nil
        case "look": return L("Couldn’t check for updates. Check your internet connection.")
        case "get": return L("The download stopped. You can pick up where it left off.")
        case "damaged": return L("The downloaded file was damaged, so it wasn’t used. Download it again.")
        case "space": return L("Your Mac is low on storage. Free up about 400 MB and try again.")
        case "place": return L("Move Parrot to the Applications folder, then try again.")
        default: return L("Couldn’t update. Download the new version and install it yourself.")
        }
    }

    func updateRow() -> SettingRow {
        SettingRow { [unowned self] in
            let v = update, name = L("Updates"), mine = "Parrot \(v.mine)"
            func small(_ s: String, bad: Bool = false) -> NSAttributedString { TextStyle.small.string(s, color: bad ? Color.error : Color.muted) }
            let look = { Button(L("Check for updates"), size: .sheet) { self.updateAsked = true; Shell.call("update.look") } }
            let install = { Button(L("Update", in: "app"), kind: .primary, size: .sheet) { self.startUpdate() } }
            let cancel = { Button(L("Cancel"), size: .sheet) { self.cancelUpdate() } }
            if let trouble = updateTrouble {
                let button = v.why == "look" ? look() : v.why == "swap" ? Button(L("Open download page"), size: .sheet) { self.openReleases() } : install()
                return .init(name: name, right: button, small: small(trouble, bad: true))
            }
            switch v.state {
            case "looking":
                let button = look(); button.isEnabled = false
                return .init(name: name, right: button, small: small(L("Checking for updates…")))
            case "latest": return .init(name: name, right: look(), small: small(L("{0} · Up to date", mine)))
            case "getting":
                let bar = Bar()
                bar.value = v.got / v.size
                bar.setAccessibilityLabel(L("Update download"))
                updateBar = bar
                return .init(name: name, right: cancel(), small: small(L("Downloading the new version.")), wide: bar)
            case "got" where updateWanted: return .init(name: name, right: cancel(), small: small(isBusy ? updateWait : L("Updating. Parrot will reopen shortly.")))
            case "swapping", "swapped": return .init(name: name, small: small(L("Updating. Parrot will reopen shortly.")))
            case "new", "got": return .init(name: name, right: install(), small: small(L("Parrot {0} is available.", v.version)))
            default: return .init(name: name, right: look(), small: small(mine))
            }
        }
    }
}
