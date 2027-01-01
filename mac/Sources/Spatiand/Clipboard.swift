//  Clipboard.swift — copy here, paste there, and the other way round.
//
//  The session holds the clipboard for everything it can see (see spatiand-stream's
//  clipboard.rs), so this end does two things: when the Mac's pasteboard changes it says what is
//  on it, and when the host says its clipboard changed it puts that on the pasteboard. Small
//  text travels with the announcement; longer text and an image are fetched when announced, up to
//  a limit, because a pasteboard cannot wait on a network to answer a paste.
//
//  A password copied in a password manager, which marks it, is announced as any other copy but
//  without its text: that is read, and sent, when something pastes it. (The owner, 2026-12-28:
//  "announce such copy".) One copied on the other end is here as a promise, asked for when
//  something on this Mac pastes it: whichever end this Mac is.
//
//  Text and PNG images. Anything else is announced by neither end.

import AppKit

final class ClipboardSync: NSObject, NSPasteboardItemDataProvider {
    /// The Mac's clipboard (`usual`), or the one a test hands it.
    let board: NSPasteboard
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
    /// The change that was this end promising a secret there (`promiseSecret`).
    private var promised: Int?
    /// The secret asked for of the other end, and a paste here that waits for it.
    private var secretAsked = false
    private var secretCame: String?
    /// Text too long to come with its offer has been asked for, to be put here as it comes.
    private var textAsked = false

    /// Say something to the host.
    var send: (([String: Any]) -> Void)?
    var connected = false {
        // What is already on the pasteboard is offered at once: a person copies, then connects,
        // then pastes, and the host would otherwise have nothing to paste.
        didSet { if connected { lastChange = board.changeCount; offer() } }
    }

    init(board: NSPasteboard) {
        self.board = board
        super.init()
        lastChange = board.changeCount
    }

    override convenience init() { self.init(board: ClipboardSync.usual) }

    /// The Mac's clipboard, for the Spatiand the owner runs, which is started with no option. **One
    /// started with an option is a test's (`--selftest-...`, `--preview`, `--serve-host`) and never
    /// has the owner's clipboard**: what he has copied is neither sent to what it tests nor taken
    /// from him. `SPATIAND_PASTEBOARD` names another for either.
    private static var usual: NSPasteboard {
        if let named = ProcessInfo.processInfo.environment["SPATIAND_PASTEBOARD"] { return NSPasteboard(name: .init(named)) }
        if CommandLine.arguments.dropFirst().contains(where: { $0.hasPrefix("--") }) { return NSPasteboard(name: .init("id.prasetya.spatiand.test")) }
        return NSPasteboard.general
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
            if secretAsked { CFRunLoopStop(CFRunLoopGetCurrent()) }
            secretAsked = false
            textAsked = false
            if secret {
                // Also when an older one sent it with its text, which is then not looked at.
                promiseSecret()
            } else if let text = offer["text"] as? String {
                // Already what is there: writing it again would only tell the next end it changed, and two
                // ends of one pasteboard (a client and a host on one Mac) would pass it back and forth for ever.
                // (Not looked at while it is a secret: a promise, this end's or another's of this app, would be fetched for it.)
                if board.types?.contains(concealed) != true, board.string(forType: .string) == text { return }
                put { board.setString(text, forType: .string) }
            } else if types.contains(where: { $0.lowercased() == "image/png" }),
                      ((offer["bytes"] as? NSNumber)?.intValue ?? Int.max) <= eagerImage {
                send?(["Clipboard": ["Want": ["mime_type": "image/png"]]])
            } else if types.contains(where: { $0.lowercased().hasPrefix("text/plain") || $0 == "UTF8_STRING" }),
                      ((offer["bytes"] as? NSNumber)?.intValue ?? Int.max) <= eagerImage {
                // Fetched now, as the picture is, and as the Beam Pro does (local_board.rs).
                textAsked = true
                send?(["Clipboard": ["Want": ["mime_type": "text/plain;charset=utf-8"]]])
            }
        } else if let want = body["Want"] as? [String: Any], let mime = want["mime_type"] as? String {
            answer(mime)
        } else if secretAsked, let data = body["Data"] as? [String: Any],
                  (data["mime_type"] as? String)?.lowercased().hasPrefix("text/plain") == true {
            secretAsked = false
            secretCame = (data["bytes"] as? String).flatMap { Data(base64Encoded: $0) }.map { String(decoding: $0, as: UTF8.self) } ?? ""
            // The paste that waits (`provideDataForType`) goes on now, and not when its time is up.
            CFRunLoopStop(CFRunLoopGetCurrent())
        } else if textAsked, let data = body["Data"] as? [String: Any],
                  (data["mime_type"] as? String)?.lowercased().hasPrefix("text/plain") == true {
            textAsked = false
            let text = (data["bytes"] as? String).flatMap { Data(base64Encoded: $0) }.map { String(decoding: $0, as: UTF8.self) } ?? ""
            if text.isEmpty || (board.types?.contains(concealed) != true && board.string(forType: .string) == text) { return }
            put { board.setString(text, forType: .string) }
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

    // MARK: a secret of the other end's

    /// On the pasteboard as a promise: its text is asked of the other end when something pastes.
    private func promiseSecret() {
        let item = NSPasteboardItem()
        item.setDataProvider(self, forTypes: [.string])
        item.setData(Data(), forType: concealed)
        item.setData(Data(), forType: fromSession)
        put { board.writeObjects([item]) }
        promised = board.changeCount
    }

    /// Something on this Mac pastes the secret, and waits. **The answer comes as a block of the run
    /// loop** (`Room`, `HostLink`, `Link`), which this wait goes on serving wherever it is asked from:
    /// a block of the main queue would not be run where macOS asks from inside another of that queue's,
    /// and nothing of Apple's says that it does not. Empty after 5 s, as a paste on a Linux host is.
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
