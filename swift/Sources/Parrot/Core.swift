// Rust (crates/shell) handles files and talks to the worker. Only JSON text passes through here.
import Foundation
import CShell

typealias Obj = [String: Any]

extension Dictionary where Key == String, Value == Any {
    func str(_ k: String) -> String? { self[k] as? String }
    // In JSON, 0 and 1 are numbers and true and false are booleans. macOS sometimes converts between them, so check the actual type
    private func number(_ k: String, bool: Bool) -> NSNumber? {
        guard let n = self[k] as? NSNumber, (CFGetTypeID(n) == CFBooleanGetTypeID()) == bool else { return nil }
        return n
    }
    func num(_ k: String) -> Double? { number(k, bool: false)?.doubleValue }
    func flag(_ k: String) -> Bool { number(k, bool: true)?.boolValue ?? false }
    func obj(_ k: String) -> Obj? { self[k] as? Obj }
    func list(_ k: String) -> [Obj] { (self[k] as? [Any])?.compactMap { $0 as? Obj } ?? [] }
}

func toJSON(_ value: Any) -> String {
    guard let data = try? JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed]) else { return "null" }
    return String(decoding: data, as: UTF8.self)
}

func fromJSON(_ text: String) -> Any? {
    try? JSONSerialization.jsonObject(with: Data(text.utf8), options: [.fragmentsAllowed])
}

/// Why the worker said no. Same shape as in crates/worker/src/fail.rs.
struct Failure: Error {
    var code = "", reason = "", title = "", hint = ""
    init(_ o: Obj?) { code = o?.str("code") ?? ""; reason = o?.str("reason") ?? ""; title = o?.str("title") ?? ""; hint = o?.str("hint") ?? "" }
    /// Any error that didn't come from the worker counts as an unknown failure.
    init(_ error: Error) { self = error as? Failure ?? Failure(nil) }
    /// What to show the user.
    var shown: (title: String, hint: String) {
        (reason == "no-model" ? L("Download the speech recognition model first.") : title.isEmpty ? L("Couldn’t transcribe this video") : L(title), hint.isEmpty ? "" : L(hint))
    }
}

/// Receives events from Rust. A C function can't capture values, so there is just one.
private let heard: @convention(c) (UnsafePointer<CChar>?) -> Void = { text in
    guard let text, let event = fromJSON(String(cString: text)) as? Obj else { return }
    DispatchQueue.main.async { MainActor.assumeIsolated { Shell.shared.take(event) } }
}

@MainActor
final class Shell {
    static let shared = Shell()
    var onNews: ((String, Any?) -> Void)?
    var onLink: ((Int) -> Void)?
    private var waiting: [Int: CheckedContinuation<Any?, Error>] = [:]
    private var last = 0

    /// Sets up the paths, and in dev builds the guard against writing outside .dev/. Call it before any other macOS API. Returns the reason if it fails.
    nonisolated static func open() -> String? {
        guard let error = parrot_open() else { return nil }
        defer { parrot_free(error) }
        return String(cString: error)
    }

    /// Connects to the worker and starts listening for events. Call it once the UI is ready to receive them.
    func start() { parrot_start(heard) }

    func front(_ yes: Bool) { parrot_front(yes ? 1 : 0) }

    /// Sends a request to the worker.
    func ask(_ method: String, _ params: Obj = [:]) async throws -> Any? {
        last += 1
        let id = last
        return try await withCheckedThrowingContinuation { done in
            waiting[id] = done
            parrot_ask(Double(id), method, toJSON(params))
        }
    }

    func askObj(_ method: String, _ params: Obj = [:]) async throws -> Obj { (try await ask(method, params) as? Obj) ?? [:] }

    fileprivate func take(_ event: Obj) {
        switch event.str("event") {
        case "answer":
            guard let done = waiting.removeValue(forKey: Int(event.num("id") ?? 0)) else { return }
            if let error = event.obj("error") { done.resume(throwing: Failure(error)) } else { done.resume(returning: event["result"]) }
        case "news": onNews?(event.str("name") ?? "", event["data"])
        case "link": onLink?(Int(event.num("tries") ?? 0))
        default: break
        }
    }

    /// Things that finish right here on the Mac (settings, Claude Code connection, logs). Blocks until the answer is ready.
    @discardableResult
    nonisolated static func call(_ what: String, _ more: Obj = [:]) -> Obj {
        var request = more
        request["do"] = what
        guard let answer = parrot_do(toJSON(request)) else { return [:] }
        defer { parrot_free(answer) }
        return fromJSON(String(cString: answer)) as? Obj ?? [:]
    }
}
