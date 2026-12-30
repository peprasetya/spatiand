//  HostLink.swift — this Mac as a host, as Swift sees the Rust transport.
//
//  The other half of `Link`: that one is a session talking to a host, this one is a host
//  hearing a session. Messages are JSON; pictures go the other way as bytes.

import CSpatiand
import Foundation

final class HostLink {
    /// A device has connected: who, a short name, where from, and whether it is paired.
    var onJoined: (([String: Any]) -> Void)?
    /// How a pairing went: {"paired": short}, {"wrong": {who, left}} or {"locked": true}.
    var onPairing: (([String: Any]) -> Void)?
    /// A session has been let in and should be greeted.
    var onAttached: (() -> Void)?
    /// What the session said: a `ClientMessage` as serde writes it.
    var onSaid: (([String: Any]) -> Void)?
    /// The session is gone; `refused` if it never got in.
    var onLeft: ((Bool) -> Void)?
    /// A link that went to the device is to be opened on this Mac after all: {id, url, app, why}
    /// (`MacLinks.cameBack`). Never printed whole.
    var onLink: (([String: Any]) -> Void)?

    /// The Rust side, until `stop` lets go of it. Pictures and sound are given from threads of their
    /// own (an encoder holds this link), so it is only ever used under `lock`: one taken before a
    /// stop is never used after it has been freed.
    private var core: OpaquePointer?
    private let lock = NSLock()

    /// `body` with the core, under the lock; nothing once the link has been stopped.
    @discardableResult
    private func withCore<T>(_ body: (OpaquePointer) -> T) -> T? {
        lock.lock()
        defer { lock.unlock() }
        guard let core else { return nil }
        return body(core)
    }

    init?(identityDir: String, port: UInt16) {
        try? FileManager.default.createDirectory(atPath: identityDir, withIntermediateDirectories: true)
        let me = Unmanaged.passUnretained(self).toOpaque()
        core = sp_host_start(identityDir, port, me) { user, json in
            guard let user, let json else { return }
            let link = Unmanaged<HostLink>.fromOpaque(user).takeUnretainedValue()
            let text = String(cString: json)
            guard let object = (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any] else { return }
            // (The clipboard's by the run loop: `ClipboardSync.pasteboard(_:item:provideDataForType:)`.)
            if let said = object["said"] as? [String: Any], said["Clipboard"] != nil {
                CFRunLoopPerformBlock(CFRunLoopGetMain(), CFRunLoopMode.commonModes.rawValue) { link.onSaid?(said) }
                CFRunLoopWakeUp(CFRunLoopGetMain())
                return
            }
            DispatchQueue.main.async {
                if let joined = object["joined"] as? [String: Any] {
                    link.onJoined?(joined)
                } else if object["attached"] != nil {
                    link.onAttached?()
                } else if let said = object["said"] {
                    if let message = said as? [String: Any] {
                        link.onSaid?(message)
                    } else if let name = said as? String {
                        // A message with no fields is its bare name.
                        link.onSaid?([name: NSNull()])
                    }
                } else if let left = object["left"] as? [String: Any] {
                    link.onLeft?((left["refused"] as? Bool) ?? false)
                } else if let pairing = object["pairing"] as? [String: Any] {
                    link.onPairing?(pairing)
                } else if let back = object["link"] as? [String: Any] {
                    link.onLink?(back)
                }
            }
        }
        if core == nil { return nil }
    }

    /// **This Mac stops being a host**: a device using it is told so, and given a moment to hang up
    /// (`sp_host_stop`: two seconds at most, at once with none), and nothing more is heard from it --
    /// as a Linux host is stopped. Once: after it the link says, sends and hears nothing, and a second
    /// call, or the `deinit`, does nothing. On the main thread, which it holds for that moment.
    func stop() {
        lock.lock()
        let stopping = core
        core = nil
        lock.unlock()
        if let stopping { sp_host_stop(stopping) }
    }

    deinit { stop() }

    var fingerprint: String {
        withCore { (core) -> String in
            guard let raw = sp_host_fingerprint(core) else { return "" }
            defer { sp_free_string(raw) }
            return String(cString: raw)
        } ?? ""
    }

    /// Say a `HostMessage`, as the JSON serde reads it.
    func say(_ message: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: message),
              let text = String(data: data, encoding: .utf8) else { return }
        withCore { sp_host_say($0, text) }
    }

    /// An application here asks for a link to be opened: whether it was sent to the device, where SpatiMesh
    /// opens it. `app` and `asker` as `MacLinks.inUse` has them. (Why one stays is in the log, without it.)
    func openLink(_ url: String, app: String, asker: UInt32) -> Bool {
        (withCore { sp_host_open_link($0, url, app, asker, nil) } ?? 0) == 1
    }

    /// How much has come from the session so far (`sp_host_heard`): one that stands still for longer than a
    /// second says that the device is out of reach.
    func heard() -> UInt64 { withCore { sp_host_heard($0) } ?? 0 }

    /// A link as it may be written down: its scheme and host, no more.
    static func forLog(_ url: String) -> String {
        guard let raw = sp_link_for_log(url) else { return "an address" }
        defer { sp_free_string(raw) }
        return String(cString: raw)
    }

    func video(window: UInt16, keyframe: Bool, capturedMicros: UInt64, _ data: Data) {
        data.withUnsafeBytes { raw in
            guard let base = raw.bindMemory(to: UInt8.self).baseAddress else { return }
            withCore { sp_host_video($0, window, keyframe ? 1 : 0, capturedMicros, base, data.count) }
        }
    }

    /// Sound of one application, as interleaved 16-bit samples.
    func audio(app: String, channels: Int, _ pcm: Data) {
        pcm.withUnsafeBytes { raw in
            guard let base = raw.bindMemory(to: UInt8.self).baseAddress else { return }
            withCore { sp_host_audio($0, app, UInt16(channels), base, pcm.count) }
        }
    }

    /// Open pairing and get the code to show here, or close it (nil).
    @discardableResult
    func openPairing(_ open: Bool) -> String? {
        withCore { (core) -> String? in
            guard let raw = sp_host_open_pairing(core, open ? 1 : 0) else { return nil }
            defer { sp_free_string(raw) }
            return String(cString: raw)
        } ?? nil
    }
    func trust(_ fingerprint: String) { withCore { sp_host_trust($0, fingerprint) } }
}
