//  Clipboard.swift — copy here, paste there, and the other way round.
//
//  The session holds the clipboard for everything it can see (see spatiand-stream's
//  clipboard.rs), so this end does two things: when the Mac's pasteboard changes it says what is
//  on it, and when the host says its clipboard changed it puts that on the pasteboard. Small
//  text travels with the announcement; an image is fetched when it is announced, up to a limit,
//  because a pasteboard cannot wait on a network to answer a paste.
//
//  A password copied in a password manager, which marks it, is announced as any other copy but
//  without its text: that is read, and sent, when something pastes it. (The owner, 2026-12-28:
//  "announce such copy".)
//
//  Text and PNG images. Anything else is announced by neither end.

import AppKit

final class ClipboardSync: NSObject, NSPasteboardItemDataProvider {
    /// The Mac's clipboard; a pasteboard of its own when `SPATIAND_PASTEBOARD` names one, so a
    /// test leaves the owner's clipboard alone.
    let board = ProcessInfo.processInfo.environment["SPATIAND_PASTEBOARD"].map { NSPasteboard(name: .init($0)) } ?? NSPasteboard.general
    private var lastChange = 0
    private var heard: [NSObjectProtocol] = []
    private var offeredText: String?
    private var offeredImage: Data?
    private let eagerText = 256 * 1024
    /// The largest image fetched without being asked: bigger waits for a person to want it, which
    /// this end cannot yet see, so it is left behind.
    private let eagerImage = 8 << 20
    /// The change of the pasteboard that was a secret, offered without its text: what a paste is
    /// given while it is still the pasteboard's last.
    private var offeredSecret: Int?
    /// The change that was this end promising a secret there (`promisesSecrets`).
    private var promised: Int?
    /// The secret asked for of the other end, and a paste here that waits for it.
    private var secretAsked = false
    private var secretCame: String?
    /// This Mac is the host: a secret of the session's is on its pasteboard as a promise, fetched
    /// when something here pastes and not before. For the session's own Mac it is fetched when it
    /// is announced, as on the Beam Pro.
    var promisesSecrets = false

    /// Say something to the host.
    var send: (([String: Any]) -> Void)?
    var connected = false {
        // What is already on the pasteboard is offered at once: a person copies, then connects,
        // then pastes, and the host would otherwise have nothing to paste.
        didSet { if connected { lastChange = board.changeCount; offer() } }
    }

    override init() {
        super.init()
        lastChange = board.changeCount
    }

    /// **Looked at when a copy could matter, not every 0.4 seconds.** macOS says nothing when
    /// the pasteboard changes, so it is looked at when an application is brought forward (a copy
    /// made in one, to be pasted in another -- this one's windows among them), when something
    /// here was done that may have copied (`PasteboardEvents.poke`: a click or a Command key in a
    /// Mac window in the room or a session's, a menu chosen, the room's keys going to another
    /// window), and before a paste in this Mac's own windows of a host's (`flush`). A copy made
    /// while nothing else happens is offered at the next of those.
    func start() {
        guard heard.isEmpty else { return }
        heard.append(NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main) { [weak self] _ in self?.poll() })
        heard.append(NotificationCenter.default.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in self?.poll() })
        heard.append(NotificationCenter.default.addObserver(forName: PasteboardEvents.mayHaveChanged, object: nil, queue: .main) { [weak self] _ in self?.poll() })
    }

    // MARK: the Mac's clipboard changed

    /// Say now if the pasteboard changed since last said. True when something was said, so the
    /// caller can let it arrive before a paste.
    @discardableResult
    func flush() -> Bool {
        let before = lastChange
        poll()
        return lastChange != before
    }

    private func poll() {
        let count = board.changeCount
        guard count != lastChange else { return }
        lastChange = count
        guard connected else { return }
        offer()
    }

    /// What a password manager puts beside a password it copies (nspasteboard.org's convention);
    /// a secret from the room is put here marked so.
    private let concealed = NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")
    /// Beside a secret that came from a session, which is not offered on: it would come back round to
    /// a Mac that is in a session both ways, each time as a new copy.
    private let fromSession = NSPasteboard.PasteboardType("id.prasetya.spatiand.secret")
    /// What a Wayland source offers beside a secret it copies (KDE's convention, which password
    /// managers follow): crates/spatiand/src/remote/local_board.rs's SECRET_HINT.
    private let secretHint = "x-kde-passwordManagerHint"

    private func offer() {
        // A password copied in a password manager is offered without its text, which is not read
        // here until something pastes it, as on the Beam Pro (PhoneClipboard.java).
        if board.types?.contains(concealed) == true {
            guard board.types?.contains(fromSession) == false, board.types?.contains(.string) == true else { return }
            offeredSecret = board.changeCount
            offeredText = nil
            offeredImage = nil
            send?(["Clipboard": ["Offer": [
                "mime_types": ["text/plain;charset=utf-8", secretHint], "text": NSNull(), "bytes": 0,
            ]]])
            return
        }
        if let text = board.string(forType: .string), !text.isEmpty {
            let bytes = text.utf8.count
            offeredText = text
            offeredImage = nil
            offeredSecret = nil
            send?(["Clipboard": ["Offer": [
                "mime_types": ["text/plain;charset=utf-8"],
                "text": bytes <= eagerText ? text as Any : NSNull(),
                "bytes": bytes,
            ]]])
        } else if let png = pngFromBoard() {
            offeredImage = png
            offeredText = nil
            offeredSecret = nil
            send?(["Clipboard": ["Offer": [
                "mime_types": ["image/png"], "text": NSNull(), "bytes": png.count,
            ]]])
        }
    }

    private func pngFromBoard() -> Data? {
        if let png = board.data(forType: .png) { return png }
        guard let tiff = board.data(forType: .tiff), let rep = NSBitmapImageRep(data: tiff) else { return nil }
        return rep.representation(using: .png, properties: [:])
    }

    // MARK: the host's clipboard changed, or someone there pasted

    /// `body` is the Clipboard message's content: `["Offer": {...}]`, `["Want": {...}]` or `["Data": {...}]`.
    func fromHost(_ body: [String: Any]) {
        if let offer = body["Offer"] as? [String: Any] {
            let types = (offer["mime_types"] as? [String]) ?? []
            let secret = types.contains { $0.lowercased() == secretHint.lowercased() }
            secretAsked = false
            if secret, promisesSecrets {
                // Also when an older session sent it with its text, which is then not looked at.
                promiseSecret()
            } else if let text = offer["text"] as? String {
                // Already what is there: writing it again would only tell the next end it changed, and two
                // ends of one pasteboard (a client and a host on one Mac) would pass it back and forth for ever.
                // (Not looked at while it is a promise of this end's: that would fetch it.)
                if board.changeCount != promised, board.string(forType: .string) == text { return }
                putText(text, secret: secret)
            } else if secret {
                secretAsked = true
                send?(["Clipboard": ["Want": ["mime_type": "text/plain;charset=utf-8"]]])
            } else if types.contains(where: { $0.lowercased() == "image/png" }),
                      ((offer["bytes"] as? NSNumber)?.intValue ?? Int.max) <= eagerImage {
                send?(["Clipboard": ["Want": ["mime_type": "image/png"]]])
            }
        } else if let want = body["Want"] as? [String: Any], let mime = want["mime_type"] as? String {
            answer(mime)
        } else if secretAsked, let data = body["Data"] as? [String: Any],
                  (data["mime_type"] as? String)?.lowercased().hasPrefix("text/plain") == true {
            secretAsked = false
            let text = (data["bytes"] as? String).flatMap { Data(base64Encoded: $0) }.map { String(decoding: $0, as: UTF8.self) } ?? ""
            if promisesSecrets {
                secretCame = text
            } else if !text.isEmpty {
                putText(text, secret: true)
            }
        } else if let data = body["Data"] as? [String: Any], let mime = data["mime_type"] as? String,
                  mime.lowercased() == "image/png", let encoded = data["bytes"] as? String,
                  let png = Data(base64Encoded: encoded) {
            put { board.setData(png, forType: .png) }
        }
    }

    private func answer(_ mime: String) {
        var bytes: Data?
        if mime.lowercased() == "image/png" {
            bytes = offeredImage
        } else if let change = offeredSecret {
            // Its own clipboard histories ask the hint of a host, whose bytes are this word.
            if mime.lowercased() == secretHint.lowercased() {
                bytes = Data("secret".utf8)
            } else {
                // Empty when it is there no longer (another copy, or cleared by its password
                // manager), so that the paste ends.
                let there = board.changeCount == change && board.types?.contains(concealed) == true
                bytes = Data((there ? board.string(forType: .string) ?? "" : "").utf8)
            }
        } else if let text = offeredText {
            bytes = Data(text.utf8)
        }
        guard let bytes else { return }
        send?(["Clipboard": ["Data": ["mime_type": mime, "bytes": bytes.base64EncodedString()]]])
    }

    private func putText(_ text: String, secret: Bool) {
        put {
            let written = board.setString(text, forType: .string)
            if secret {
                board.setData(Data(), forType: concealed)
                board.setData(Data(), forType: fromSession)
            }
            return written
        }
    }

    // MARK: a secret of the session's, on a host

    /// On the pasteboard as a promise: its text is asked of the session when something pastes.
    private func promiseSecret() {
        let item = NSPasteboardItem()
        item.setDataProvider(self, forTypes: [.string])
        item.setData(Data(), forType: concealed)
        item.setData(Data(), forType: fromSession)
        put { board.writeObjects([item]) }
        promised = board.changeCount
    }

    /// Something on this Mac pastes the secret, and waits. The answer comes through the main queue,
    /// which the run loop goes on serving meanwhile; empty after 5 s, as a paste on a Linux host is.
    func pasteboard(_ pasteboard: NSPasteboard?, item: NSPasteboardItem, provideDataForType type: NSPasteboard.PasteboardType) {
        guard type == .string, connected, board.changeCount == promised, !secretAsked else {
            item.setString("", forType: type)
            return
        }
        secretCame = nil
        secretAsked = true
        send?(["Clipboard": ["Want": ["mime_type": "text/plain;charset=utf-8"]]])
        let until = Date().addingTimeInterval(5)
        while secretCame == nil, secretAsked, connected, Date() < until {
            RunLoop.current.run(mode: .default, before: until)
        }
        item.setString(secretCame ?? "", forType: type)
        secretCame = nil
        secretAsked = false
    }

    /// Write to the pasteboard without taking our own change for the owner's.
    private func put(_ write: () -> Bool) {
        board.clearContents()
        _ = write()
        lastChange = board.changeCount
    }
}
