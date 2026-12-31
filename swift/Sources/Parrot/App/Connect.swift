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
        case "on": said = "연결했어요. 새로 여는 Claude Code에서 링크만 주면 돼요."
        case "off": said = "연결을 껐어요. 만든 폴더는 휴지통에 있어요.\(wasEdited ? " 직접 고친 내용도 그 안에 있어요." : "")"
        case "renewed": said = "연결 파일을 새로 바꿨어요."
        case "failed": said = "연결 파일을 바꾸지 못했어요. 폴더에 쓸 수 있는지 확인해 주세요."
        default: said = nil
        }
        if let said { toast(said) }
        if v.ask && root.sheets.isEmpty { askRenew() }
    }

    func connectRow() -> SettingRow {
        SettingRow { [unowned self] in
            let v = connection, on = v?.state == "on", taken = v?.state == "taken" && refused
            let toggle = Switch(label: "Claude Code에 연결")
            toggle.isOn = on
            // Move the switch only after the change has really happened
            toggle.onPress = { [unowned self] in
                if on { wasEdited = v?.edited ?? false; putConnection(Shell.call("disconnect")); return }
                if v?.state == "taken" { refused = true; settingRows.forEach { $0() }; return }
                if let v { askConnect(v) }
            }
            var small = TextStyle.small.string("켜면 Claude Code에 링크만 줘도 이 앱으로 스크립트를 추출해서 읽어요.", color: Color.muted)
            var more: Button?
            if taken {
                small = TextStyle.small.string("같은 이름의 스킬이 이미 있어서 연결하지 않았어요.", color: Color.error)
                more = Button("Finder에서 보기", size: .sheet) { if let p = Shell.call("paths").str("skill") { self.reveal(p) } }
            } else if v?.stale == true { more = Button("연결 파일 바꾸기…", size: .sheet) { self.askRenew() } }
            return .init(name: "Claude Code에 연결", right: toggle, small: small, more: more)
        }
    }

    private func askConnect(_ v: Connection) {
        let box = root.sheet("Claude Code에 연결")
        box.title("Claude Code에 연결할까요?"); box.text("아래 폴더 하나만 새로 만들어요. 원래 있던 설정은 바꾸지 않아요.")
        box.code("\(tilde(v.place))\n\n\(v.text)"); box.text("끄면 이 폴더만 휴지통으로 보내요.")
        box.row([Button("취소", size: .sheet) { box.close() },
                 Button("연결", kind: .primary, size: .sheet) { box.close(); self.putConnection(Shell.call("connect", ["mark": v.mark])) }])
    }

    /// For when the app or the library has moved, or a new version is out, and the connection file has to change too.
    func askRenew() {
        guard let v = connection else { return }
        let old = (v.now ?? "").components(separatedBy: "\n"), fresh = v.text.components(separatedBy: "\n")
        let gone = old.filter { !fresh.contains($0) }.map { "- \($0)" }, new = fresh.filter { !old.contains($0) }.map { "+ \($0)" }
        let change = (gone + new).joined(separator: "\n")
        let box = root.sheet("Claude Code 연결 파일 바꾸기")
        box.title("Claude Code 연결 파일을 새로 바꿀까요?"); box.text("-가 붙은 줄이 +가 붙은 줄로 바뀌어요.\(v.edited ? " 직접 고친 파일은 휴지통에 남겨요." : "")")
        box.code("\(tilde(v.place))\n\n\(change)")
        box.row([Button("나중에", size: .sheet) { box.close(); self.connection?.ask = false; Shell.call("later", ["mark": v.mark]) },
                 Button("바꾸기", kind: .primary, size: .sheet) { box.close(); self.putConnection(Shell.call("renew", ["mark": v.mark])) }])
    }
}
