// The data the UI works with, read from the JSON the worker sends.
import AppKit

struct Hit { let para: Int, at: Double, before: String, word: String, after: String }

/// One transcript in the library list.
struct ScriptInfo {
    var videoId: String?, title: String, channel: String, seconds: Double, written: String, path: String, modified: Double, unsaved: Bool
    var count = 0, hits: [Hit] = []
    /// Identifies the video. A file without a link is identified by its path.
    var key: String { videoId ?? path }

    init(_ o: Obj) {
        videoId = o.str("videoId"); title = o.str("title") ?? ""; channel = o.str("channel") ?? ""; seconds = o.num("seconds") ?? 0
        written = o.str("written") ?? ""; path = o.str("path") ?? ""; modified = o.num("modified") ?? 0; unsaved = o.flag("unsaved")
        count = Int(o.num("count") ?? 0)
        hits = o.list("hits").map { Hit(para: Int($0.num("para") ?? 0), at: $0.num("at") ?? 0, before: $0.str("before") ?? "", word: $0.str("word") ?? "", after: $0.str("after") ?? "") }
    }
}

struct Para: Equatable { let at: Double, text: String
    /// The mark for a silent part, in the user's language. Transcripts made before Parrot spoke English have it in Korean.
    private static func shown(_ text: String) -> String { text == "(no speech)" || text == "(말 없음)" ? L("(no speech)") : text }
    static func list(_ o: Obj) -> [Para] { o.list("paragraphs").map { Para(at: $0.num("at") ?? 0, text: shown($0.str("text") ?? "")) } }
}

struct Script { var info: ScriptInfo, paragraphs: [Para] }

struct Job {
    var videoId: String, title: String, channel: String, duration: Double, state: String, order: Double, language: String?, redo: Bool
    var progress: Double, failure: Failure?, retrying: Bool
    /// The model it is or will be transcribed with, once that is set
    var model: String?, need: Need?

    init(_ o: Obj) {
        videoId = o.str("videoId") ?? ""; title = o.str("title") ?? ""; channel = o.str("channel") ?? ""; duration = o.num("duration") ?? 0
        state = o.str("state") ?? ""; order = o.num("order") ?? 0; language = o.str("language"); redo = o.flag("redo")
        progress = o.num("progress") ?? 0; failure = o.obj("failure").map(Failure.init); retrying = o.flag("retrying")
        model = o.str("model"); need = state == "model" ? Need(o.obj("need") ?? [:]) : nil
    }

    var percent: Double { state == "downloading" ? progress * 100 : state == "transcribing" ? min(100, progress / max(duration, 0.001) * 100) : 0 }
    var showsBar: Bool { state == "downloading" || state == "transcribing" }
    /// Once the video is loaded, wait on the reading screen even before any text comes out.
    var reading: Bool { state == "transcribing" }
    /// It can't go on until the user agrees to a download.
    var asks: Bool { need.map { $0.state != "downloading" } ?? false }
    /// Whether the videos behind it wait for it. One that needs a model lets them pass, except a redo whose Whisper is on its way. Same as holds_the_line in crates/worker/src/hub/model.rs.
    var inLine: Bool { state != "failed" && (need.map { redo && $0.state == "downloading" && $0.model != "TinyASR" } ?? true) }
}

/// A model that has to be downloaded for a video. Same shape as need_view in crates/worker/src/hub/model.rs.
struct Need {
    /// "none", "downloading" or "stopped"
    var state: String, model: String, languages: [String], size: Double, got: Double, failure: Failure?
    /// TinyASR has no model for this language, so Whisper is offered
    var swap: Bool
    init(_ o: Obj) {
        state = o.str("state") ?? "none"; model = o.str("model") ?? ""; swap = o.flag("swap"); size = o.num("size") ?? 0; got = o.num("got") ?? 0
        failure = o.obj("failure").map(Failure.init); languages = (o["languages"] as? [String]) ?? []
    }
    private var names: String { languages.isEmpty || swap ? model : languages.map(Words.language).joined(separator: ", ") }
    /// What to say about it below the title.
    var text: String {
        if state == "downloading" { return L("Downloading the {0} model · {1}", names, Words.bytes(got, slash: size)) }
        if let failure { return failure.shown.title }
        if swap { return L("TinyASR doesn’t support {0}. Whisper can transcribe this video.", languages.map(Words.language).joined(separator: ", ")) }
        return languages.count > 1 ? L("This video needs the {0} models.", names) : L("This video needs the {0} model.", names)
    }
    /// What the button that agrees to it says.
    var agree: String {
        if swap { return size > 0 ? L("Transcribe with Whisper · {0}", Words.bytes(size)) : L("Transcribe with Whisper") }
        if state == "stopped" { return L("Retry") }
        return L("Download · {0}", Words.bytes(size))
    }
}

struct Setup {
    /// `use` is the model in use, and `target` the one being downloaded
    var ready: Bool, state: String, size: Double, got: Double, failure: Failure?, library: String, use: String, target: String, language: String
    struct Model { let name: String, size: Double, ready: Bool, begun: Bool }
    var models: [Model]
    init(_ o: Obj) {
        ready = o.flag("ready"); state = o.str("state") ?? ""; size = o.num("size") ?? 1; got = o.num("got") ?? 0
        failure = o.obj("failure").map(Failure.init); library = o.str("library") ?? ""
        use = o.str("use") ?? ""; target = o.str("target") ?? ""; language = o.str("language") ?? "en"
        models = o.list("models").map { Model(name: $0.str("name") ?? "", size: $0.num("size") ?? 0, ready: $0.flag("ready"), begun: $0.flag("begun")) }
    }
}

/// The state of the Claude Code connection. Same shape as view in crates/shell/src/connect.rs.
struct Connection {
    var state: String, did: String, place: String, text: String, mark: String, edited: Bool, stale: Bool, ask: Bool, now: String?
    init(_ o: Obj) {
        state = o.str("state") ?? "off"; did = o.str("did") ?? ""; place = o.str("place") ?? ""; text = o.str("text") ?? ""; mark = o.str("mark") ?? ""
        edited = o.flag("edited"); stale = o.flag("stale"); ask = o.flag("ask"); now = o.str("now")
    }
}

struct Video { let videoId: String, title: String, channel: String, seconds: Double
    init(_ o: Obj) { videoId = o.str("videoId") ?? ""; title = o.str("title") ?? ""; channel = o.str("channel") ?? ""; seconds = o.num("seconds") ?? 0 }
}

/// A link that was added and whose video info is still being fetched.
@MainActor
final class Check {
    let url: String, asks: Bool
    var video: Video?
    var busy = false, off = false
    var cancel: () -> Void = {}
    let flow = Bubbles()
    init(url: String, asks: Bool) { self.url = url; self.asks = asks }
}

/// The running job open in the main pane. It takes over the dot wave from the check screen.
@MainActor
final class OpenJob {
    let key: String
    var flow: Bubbles?
    var fresh: Bool
    /// Its model has just arrived, and it goes right after the current video
    var next = false
    init(key: String, flow: Bubbles? = nil, fresh: Bool = false) { self.key = key; self.flow = flow; self.fresh = fresh }
}

@MainActor
final class OpenScript {
    var key: String, script: Script, words: String
    init(key: String, script: Script, words: String) { self.key = key; self.script = script; self.words = words }
}

/// What the main pane shows.
enum Open {
    case script(OpenScript), job(OpenJob), check(Check), refused(Failure), gone
}

// ── Highlighting search words. Same method as crates/worker/src/search.rs ──
enum Marking {
    /// The text without whitespace and case, and for each character its range in the original (UTF-16).
    static func fold(_ text: String) -> (String, [(Int, Int)]) {
        var out = "", from: [(Int, Int)] = []
        var at = 0
        for c in text.unicodeScalars {
            let len = c.utf16.count
            if !c.properties.isWhitespace {
                let low = String(c).lowercased()
                out += low
                for _ in low.utf16 { from.append((at, at + len)) }
            }
            at += len
        }
        return (out, from)
    }

    /// Where the search words occur in the text (UTF-16). `text` must already be in composed form (NFC).
    static func ranges(in text: String, words: String) -> [NSRange] {
        guard !words.isEmpty else { return [] }
        let (folded, from) = fold(text), (needle, _) = fold(words.precomposedStringWithCanonicalMapping)
        guard !needle.isEmpty else { return [] }
        let hay = folded as NSString, n = (needle as NSString).length
        var out: [NSRange] = [], at = 0
        while at <= hay.length - n {
            let r = hay.range(of: needle, options: [.literal], range: NSRange(location: at, length: hay.length - at))
            if r.location == NSNotFound { break }
            let start = from[r.location].0, end = from[r.location + n - 1].1
            out.append(NSRange(location: start, length: end - start))
            at = r.location + n
        }
        return out
    }

    /// Puts a yellow background behind the search words.
    static func mark(_ string: NSMutableAttributedString, words: String) {
        for r in ranges(in: string.string, words: words) { string.addAttribute(.backgroundColor, value: Color.mark, range: r) }
    }
}
