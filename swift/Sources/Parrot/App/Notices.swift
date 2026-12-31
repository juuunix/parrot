// Notices: toasts at the bottom, notes at the top of the main pane, and notes above a transcript.
import AppKit

extension App {
    /// Shows the result of the last action at the bottom for 5 seconds.
    @discardableResult
    func toast(_ text: String, _ label: String? = nil, ring: Bool = false, stay: Bool = false, act: (() -> Void)? = nil) -> ToastView {
        let box = ToastView(text, label: label, ring: ring, act: act) { [unowned self] in root.showToast(nil) }
        root.showToast(box)
        toastTimer?.invalidate()
        // With stay, it remains until the next toast
        if !stay { toastTimer = Timer.scheduledTimer(withTimeInterval: 5, repeats: false) { [weak self] _ in MainActor.assumeIsolated { self?.root.showToast(nil) } } }
        return box
    }

    /// A ring shows the 5 seconds left to undo. It pauses while the mouse is over the toast.
    func toastUndo(_ text: String, act: @escaping () -> Void) {
        let box = toast(text, "되돌리기", ring: true, stay: true, act: act)
        var left = 5.0, last = CACurrentMediaTime()
        toastTimer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self, weak box] t in
            MainActor.assumeIsolated {
                guard let self, let box, box.superview != nil else { t.invalidate(); return }
                let now = CACurrentMediaTime()
                if !box.hovering { left -= now - last }
                last = now
                box.button?.ring?.left = CGFloat(max(0, left / 5))
                if left <= 0 { t.invalidate(); if box.superview != nil { self.root.showToast(nil) } }
            }
        }
    }

    func drawTop() {
        var notes: [NoteView] = []
        // Even away from the setup screen, show the reason and a button when the model is not being downloaded
        if tries == 0, open != nil, let v = setup, ["none", "stopped"].contains(v.state) {
            let (why, button) = modelStop()
            let text = why.map { NoteView.text($0, bad: true, bold: "음성 인식 모델") } ?? NoteView.text("스크립트를 추출하려면 음성 인식 모델이 필요해요.")
            notes.append(NoteView(text, bad: why != nil, button: button))
        }
        if tries > 0 { notes.append(NoteView(NoteView.text(tries <= 3 ? "다시 연결하고 있어요." : "앱을 껐다 켜 주세요."))) }
        else if lost {
            let text = NoteView.text("보관함 폴더를 찾을 수 없어요. 추출한 스크립트는 따로 보관해 뒀어요.", bad: true)
            notes.append(NoteView(text, bad: true, button: Button("폴더 고르기") { self.pickFolder() }))
        }
        main.setNotes(notes)
    }

    /// The note above a transcript. If it is being transcribed again, that comes first.
    func noteFor(_ o: OpenScript) -> NoteView? {
        if let again = job(o.key), again.redo, again.state != "failed" {
            let waits = again.state == "waiting" && aheadOf(again) > 0
            return NoteView(NoteView.text(waits ? "다시 추출하려고 기다리고 있어요." : "다시 추출하고 있어요. 다 되면 새 스크립트로 바꿀게요."))
        }
        if !o.note.isEmpty { return NoteView(NoteView.text(o.note), button: Button("다시 추출") { self.askRedo(o.script.info) }) }
        return nil
    }
    func drawNote() {
        guard case .script(let o)? = open, let read = main.body as? ReadBody else { return }
        let at = main.scrollTop
        read.note?.removeFromSuperview()
        read.note = noteFor(o)
        if let n = read.note { read.addSubview(n) }
        read.needsLayout = true
        main.relayout()
        main.scrollTop = at
    }
}
