// Connects to Claude Code and disconnects from it.
import AppKit

extension App {
    private func tilde(_ path: String) -> String { !home.isEmpty && path.hasPrefix(home + "/") ? "~" + path.dropFirst(home.count) : path }

    /// Takes the state of the Claude Code connection. did is what was just done.
    func putConnection(_ o: Obj) {
        let v = Connection(o)
        connection = v
        settingRows.forEach { $0() }
        let said: String?
        switch v.did {
        case "on": said = L("Connected. Open a new Claude Code session and give it a link.")
        case "off": said = wasEdited ? L("Disconnected. The folder is in the Trash, along with your changes.") : L("Disconnected. The folder is in the Trash.")
        case "renewed": said = L("Connection file updated.")
        case "failed": said = L("Couldn’t change the connection file. Check that you can write to the folder.")
        default: said = nil
        }
        if let said { toast(said) }
        if v.ask && root.sheets.isEmpty { askRenew() }
    }

    func connectRow() -> SettingRow {
        SettingRow { [unowned self] in
            let v = connection, on = v?.state == "on", taken = v?.state == "taken" && refused
            let toggle = Switch(label: L("Connect to Claude Code"))
            toggle.isOn = on
            // Move the switch only after the change has really happened
            toggle.onPress = { [unowned self] in
                if on { wasEdited = v?.edited ?? false; putConnection(Shell.call("disconnect")); return }
                if v?.state == "taken" { refused = true; settingRows.forEach { $0() }; return }
                if let v { askConnect(v) }
            }
            var small = TextStyle.small.string(L("When this is on, give Claude Code a link and it uses this app to transcribe and read the video."), color: Color.muted)
            var more: Button?
            if taken {
                small = TextStyle.small.string(L("Not connected, because a skill with the same name already exists."), color: Color.error)
                more = Button(L("Show in Finder"), size: .sheet) { if let p = Shell.call("paths").str("skill") { self.reveal(p) } }
            } else if v?.stale == true { more = Button(L("Update connection file…"), size: .sheet) { self.askRenew() } }
            return .init(name: L("Connect to Claude Code"), right: toggle, small: small, more: more)
        }
    }

    private func askConnect(_ v: Connection) {
        let box = root.sheet(L("Connect to Claude Code"))
        box.title(L("Connect to Claude Code?")); box.text(L("This creates only the folder below. Your existing settings don’t change."))
        box.code("\(tilde(v.place))\n\n\(v.text)"); box.text(L("Turning this off moves only this folder to the Trash."))
        box.row([Button(L("Cancel"), size: .sheet) { box.close() },
                 Button(L("Connect"), kind: .primary, size: .sheet) { box.close(); self.putConnection(Shell.call("connect", ["mark": v.mark])) }])
    }

    /// For when the app or the library has moved, or a new version is out, and the connection file has to change too.
    func askRenew() {
        guard let v = connection else { return }
        let old = (v.now ?? "").components(separatedBy: "\n"), fresh = v.text.components(separatedBy: "\n")
        let gone = old.filter { !fresh.contains($0) }.map { "- \($0)" }, new = fresh.filter { !old.contains($0) }.map { "+ \($0)" }
        let change = (gone + new).joined(separator: "\n")
        let box = root.sheet(L("Update Claude Code connection file"))
        box.title(L("Update the Claude Code connection file?")); box.text(v.edited ? L("Lines marked - become the lines marked +. The file you edited goes to the Trash.") : L("Lines marked - become the lines marked +."))
        box.code("\(tilde(v.place))\n\n\(change)")
        box.row([Button(L("Later"), size: .sheet) { box.close(); self.connection?.ask = false; Shell.call("later", ["mark": v.mark]) },
                 Button(L("Update"), kind: .primary, size: .sheet) { box.close(); self.putConnection(Shell.call("renew", ["mark": v.mark])) }])
    }
}
