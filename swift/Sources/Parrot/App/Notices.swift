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

    /// A toast with a button, whose ring shows the 5 seconds left to press it. It pauses while the mouse is over the toast.
    func toastTimed(_ text: String, _ label: String, act: @escaping () -> Void) {
        let box = toast(text, label, ring: true, stay: true, act: act)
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
        if tries == 0, open != nil, let v = setup, !v.ready, v.state != "downloading" {
            let (why, button) = modelStop()
            let text = why.map { NoteView.text($0, bad: true, bold: L("Speech recognition model")) } ?? NoteView.text(L("You need the speech recognition model to transcribe videos."))
            notes.append(NoteView(text, bad: why != nil, button: button))
        }
        if tries > 0 { notes.append(NoteView(NoteView.text(tries <= 3 ? L("Reconnecting…") : L("Quit and reopen the app.")))) }
        else if lost {
            let text = NoteView.text(L("Can’t find the library folder. New transcripts are being kept safe elsewhere."), bad: true)
            notes.append(NoteView(text, bad: true, button: Button(L("Choose folder")) { self.pickFolder() }))
        }
        main.setNotes(notes)
    }

    /// The note above a transcript. If it is being transcribed again, that comes first.
    func noteFor(_ o: OpenScript) -> NoteView? {
        if let again = job(o.key), again.redo, again.state != "failed" {
            let waits = again.state == "waiting" && aheadOf(again) > 0
            if let need = again.need { return NoteView(NoteView.text(need.text, bad: need.failure != nil), bad: need.failure != nil, button: again.asks ? Button(need.agree, kind: .primary) { self.agree(again.videoId) } : Button(L("Cancel")) { self.disagree(again.videoId) }) }
            return NoteView(NoteView.text(waits ? L("Waiting to transcribe again.") : L("Transcribing again. The new transcript will replace this one when it’s done.")))
        }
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
