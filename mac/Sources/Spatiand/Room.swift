//  Room.swift — the room in the glasses: the Deck's compositor, started and fed by the app.
//
//  Everything the buddy sees in the glasses -- the windows and their frames, the launcher, the
//  settings, the pointer, the keyboard -- is drawn and decided by the compositor the Deck and the
//  Beam Pro run (crates/spatiand-mac). This is the app's side of it and deliberately thin:
//
//    * `GlassesScreen` gives it a window on the glasses' display;
//    * `RoomTap` gives it the Mac's mouse, trackpad and keyboard;
//    * `RoomWindows` gives it windows of this Mac's applications, and does to them what it asks;
//    * `PadInput` gives it game controllers;
//    * and here, the list of this Mac's applications for its launcher, the computers this Mac
//      has paired with, and whatever else it asks of a Mac.
//
//  One session for the life of the process, as on the Deck: unplugged, it goes on without them
//  (`leaveGlasses`), and plugged in again it is the room again, with every window still open.

import AppKit
import CoreAudio
import CoreServices
import AVFoundation
import CSpatiand

final class Room {
    static let shared = Room()

    let screen = GlassesScreen()
    /// (Dictation with no glasses on gives way to the room's while the room is in the glasses.)
    private(set) var running = false { didSet { if running != oldValue { MacDictation.shared.roomChanged() } } }
    /// The session is running for 2D mode: no glasses, its windows on the Mac (`DeskWindows`).
    private(set) var desk = false { didSet { if desk != oldValue { MacDictation.shared.roomChanged() } } }
    /// The session is running and the glasses have it.
    var inGlasses: Bool { running && !desk }
    private let sound = MacSound()
    /// The Mac's pasteboard kept in step with the session's clipboard, as a host's is: what is
    /// copied in Spatiand's own applications, on a host or on this Mac pastes in any of them.
    private let pasteboard = ClipboardSync()
    /// While the room places the sound: what `AudioEvents` takes to stop telling it.
    private var soundHeard: Int?
    private let soundQueue = DispatchQueue(label: "spatiand.sound", qos: .utility)
    private var soundBusy = false
    private var soundAgain = false
    /// The one look the sound needs at a time and not at a change: `MacSound.reconcile`'s answer.
    private var soundDue: DispatchWorkItem?
    var onChange: (() -> Void)?

    var status: String {
        var buffer = [CChar](repeating: 0, count: 256)
        sp_status(&buffer, buffer.count)
        let said = String(cString: buffer)
        return said.isEmpty ? screen.status : said
    }

    /// Open one of Spatiand's own applications. Without the glasses, the session is started for
    /// it in 2D mode, and its windows are the Mac's own.
    func openOwn(_ name: String) {
        if !running { startDesk() }
        sp_desk_launch(name)
    }

    /// Open a link in SpatiMesh, in the room or, without the glasses, as a window of this Mac's, for which
    /// the session is started as `openOwn` starts it. False for a link SpatiMesh is not given, or with no
    /// SpatiMesh here: nothing is started for that.
    func openLink(_ url: String) -> Bool {
        guard sp_open_link(url) else { return false }
        if !running { startDesk() }
        return true
    }

    /// The names of Spatiand's own applications that are here to run.
    static var ownApps: [String] {
        var buffer = [CChar](repeating: 0, count: 1024)
        sp_desk_apps(&buffer, buffer.count)
        return String(cString: buffer).split(separator: "\n").map(String.init)
    }

    /// 2D mode: the session with nothing to draw into and the glasses left alone; each of its
    /// windows comes to `DeskWindows` as one of the Mac's.
    private func startDesk() {
        running = true
        desk = true
        sp_hold_glasses(false)
        sp_desk(true)
        shareIdentity()
        begin(hosts: true)
    }

    /// The session itself, once, whichever way it is going to be shown. `hosts`: the computers
    /// this Mac has paired with are the session's to connect to -- told here, before it
    /// starts, which is when it takes them: told only when the glasses came, a session begun
    /// in 2D mode never had them in the room.
    private func begin(hosts: Bool) {
        if hosts { for host in Hosts.all { sp_paired_host(host.address, host.fingerprint) } }
        sp_display_scale(Double(NSScreen.main?.backingScaleFactor ?? 2))
        sp_microphone_allowed(AVCaptureDevice.authorizationStatus(for: .audio) == .authorized)
        listApplications()
        watchApplications()
        applyOutput()
        _ = AudioEvents.shared.subscribe { [weak self] in self?.applyOutput() }
        // The Mac's own key repeat (System Settings, Keyboard), for the room's applications.
        let delayMs = Int(NSEvent.keyRepeatDelay * 1000)
        let rate = Int((1.0 / max(NSEvent.keyRepeatInterval, 0.01)).rounded())
        setenv("SPATIAND_KEY_REPEAT", "\(delayMs),\(rate)", 1)
        sp_begin({ _, what, id, a, b, c, text in
            Room.shared.asked(what, id: id, a: a, b: b, c: c, text: text.map { String(cString: $0) } ?? "")
        }, nil)
        OwnScreen.shared.watch()
        pasteboard.send = { said in
            guard let data = try? JSONSerialization.data(withJSONObject: said),
                  let json = String(data: data, encoding: .utf8) else { return }
            sp_clipboard_said(json)
        }
        pasteboard.start()
        pasteboard.connected = true
    }

    /// The output chosen for Spatiand's sound, told to the room: as it starts, as another is chosen, and
    /// as the Mac's devices come and go. **One that is not here is the Mac's own output** until it is
    /// again -- unplugged, the room went on playing into nothing. (Told the same again it does nothing.)
    func applyOutput() {
        let uid = Settings.audioOutputUID ?? ""
        let device = uid.isEmpty ? nil : AudioDevices.outputs().first(where: { $0.uid == uid })
        sp_audio_output(Int32(bitPattern: device?.id ?? 0))
    }

    /// Start the room: the session, then somewhere for it to draw. From 2D mode, the session
    /// already running takes the glasses, and its windows leave the Mac for the room.
    func start(preview: Bool = false) {
        guard !running || desk else { return }
        let fromDesk = desk
        running = true
        if fromDesk {
            desk = false
            sp_desk(false)
            sp_hold_glasses(true)
        }
        shareIdentity()
        // Not when it is only being looked at: a host shows its windows to one viewer, and
        // connecting would take them from wherever they are being used.
        if !fromDesk { begin(hosts: !preview) }
        RoomTap.shared.onChange = { [weak self] in self?.onChange?() }
        RoomTap.shared.onRepeat = { RoomWindows.shared.repeated($0) }
        RoomTap.shared.overMacWindow = { RoomWindows.shared.pointerInside }
        screen.onChange = { [weak self] in self?.onChange?() }
        if preview {
            // Nothing is taken from the Mac: it is being looked at, not worn.
            sp_pointer_held(true)
            screen.startPreview()
            if MacWindows.allowed(ask: false) { RoomWindows.shared.start() }
        } else {
            // **The pointer and keys are the room's once the room is on the glasses**, not at the
            // plug-in: glasses whose USB came back without their display (dropping again and
            // again, littleotter 2026-11-10) had the room hold the trackpad while the Mac's own
            // desktop was what was on them -- no two-finger scroll in its windows, a pinch
            // zooming a room window nobody could see. Given back while the picture is gone (a
            // change of mode, a display that went), and taken again when it comes unless the
            // buddy had given them back to the Mac (Control-Option-G).
            var takeWhenShown = Settings.captureInput
            screen.onShown = { shown in
                if shown {
                    if takeWhenShown, RoomTap.allowed(ask: true) { RoomTap.shared.hold(true) }
                } else {
                    takeWhenShown = RoomTap.shared.holding
                    RoomTap.shared.hold(false)
                }
            }
            screen.start(pluggedIn: true)
            // Every window open on this Mac, in the room's list of windows.
            if MacWindows.allowed(ask: true) { RoomWindows.shared.start() }
        }
        PadInput.shared.start()
        // The Mac's notifications, under the clock.
        // (Read whatever the setting is now: `Notices` asks it each time, so that turning it on
        // in the Settings window shows them without the room starting again.)
        if RoomTap.allowed(ask: false) { Notices.shared.start(for: .room) }
        // The sound of each application with a window on show, taken and placed at that window.
        if Settings.soundPlacement, !preview || ProcessInfo.processInfo.environment["SPATIAND_DEBUG_TAP"] != nil {
            sound.onProblem = { print("sound: \($0)") }
            // **Made to match when something changed**, not every second: a window brought out
            // or put away (`RoomWindows.onShowChanged`), a process beginning or ending its sound
            // (`AudioEvents`).
            soundHeard = AudioEvents.shared.subscribe { [weak self] in self?.soundLook() }
            RoomWindows.shared.onShowChanged = { [weak self] in DispatchQueue.main.async { self?.soundLook() } }
            soundLook()
        }
    }

    /// The taps made to match the windows on show. **Off the main thread**: it asks CoreAudio
    /// about every process that is playing, which takes as long as it takes, and the pointer and
    /// keys are on the main thread. On the main thread.
    private func soundLook() {
        guard soundHeard != nil else { return }
        guard !soundBusy else { soundAgain = true; return }
        soundBusy = true
        let wanted = RoomWindows.shared.onShow, screen = RoomWindows.shared.screenOnShow
        soundQueue.async {
            let later = self.sound.reconcile(wanted: wanted, screen: screen)
            DispatchQueue.main.async {
                self.soundBusy = false
                self.soundDue?.cancel()
                self.soundDue = nil
                if self.soundAgain {
                    self.soundAgain = false
                    self.soundLook()
                } else if let later {
                    let due = DispatchWorkItem { [weak self] in self?.soundLook() }
                    self.soundDue = due
                    DispatchQueue.main.asyncAfter(deadline: .now() + max(0.5, later), execute: due)
                }
            }
        }
    }

    private func stopSoundLooks() {
        if let soundHeard { AudioEvents.shared.cancel(soundHeard) }
        soundHeard = nil
        RoomWindows.shared.onShowChanged = nil
        soundDue?.cancel()
        soundDue = nil
    }

    /// The glasses have gone, or the owner wants the windows on the Mac: the session goes on with
    /// nothing to draw into, the Mac has its pointer, keyboard and windows back, and the
    /// session's windows wait in it, put aside, to be pulled to the Mac one by one
    /// (`pullToMac`) or to be in the room again when the glasses are (`start`).
    ///
    /// Not a new process, as it was: Spatiand's own applications are the session's, and a new
    /// one ended them all. What made it one was a window of the glasses' that the window server
    /// keeps after its display has gone (see `GlassesScreen`); the room comes back on a new
    /// window, as it already does each time the glasses change mode.
    func leaveGlasses() {
        guard inGlasses else { return }
        // Out of the glasses first: what follows tells the menu's icon, which asks the room to
        // leave the glasses if it is still in them -- and was, so it came here again, for ever,
        // until the stack ran out (three crashes on 2026-11-08/09, each at an unplug).
        desk = true
        stopSoundLooks()
        // (The room's reading of them only: this Mac as a host goes on reading them for a
        // session somewhere else, which is whom they are for once the glasses have gone there.)
        Notices.shared.stop(for: .room)
        soundQueue.sync { sound.stopAll() }
        RoomTap.shared.remove()
        RoomWindows.shared.clear()
        screen.stop()
        sp_hold_glasses(false)
        sp_desk_park()
        sp_desk(true)
        print("the glasses have gone; the session goes on, its windows put aside")
        onChange?()
    }

    /// The windows put aside when the glasses went, the one in use first.
    var parked: [(id: UInt32, title: String, active: Bool)] {
        guard desk else { return [] }
        var buffer = [CChar](repeating: 0, count: 8192)
        sp_desk_parked(&buffer, buffer.count)
        return String(cString: buffer).split(separator: "\n").compactMap { line in
            let parts = line.split(separator: "\t", maxSplits: 2, omittingEmptySubsequences: false)
            guard parts.count == 3, let id = UInt32(parts[0]) else { return nil }
            return (id, String(parts[2]), parts[1] == "*")
        }
    }

    /// Bring a window put aside to the Mac, as one of its own.
    func pullToMac(_ id: UInt32) {
        sp_desk_pull(id)
    }

    /// Give everything back: the display, the pointer, the glasses' mode.
    private var stopping = false

    func stop() {
        guard running, !stopping else { return }
        stopping = true
        defer { stopping = false }
        // Nobody is left to ask for a password promised on the pasteboard: a paste of it ends at once.
        pasteboard.connected = false
        stopSoundLooks()
        unwatchApplications()
        Notices.shared.stop(for: .room)
        soundQueue.sync { sound.stopAll() }
        RoomTap.shared.remove()
        RoomWindows.shared.clear()
        DeskWindows.shared.closeAll()
        desk = false
        screen.stop(ending: true)
        OwnScreen.shared.hide()
        sp_end()
        // A moment for the session to put the glasses back in 2D before the process goes.
        let deadline = Date().addingTimeInterval(0.6)
        while sp_running(), Date() < deadline { usleep(20_000) }
        // A recording going was stopped with the session: its file is finished (the encoder's
        // last pictures waited for, up to 3 s) before the app quits, not cut off.
        _ = sp_recordings_finished(4)
        running = false
    }

    // MARK: what the compositor asks

    private func asked(_ what: Int32, id: UInt32, a: Double, b: Double, c: Double, text: String) {
        switch Int(what) {
        case SP_WINDOW_MOTION, SP_WINDOW_LEAVE, SP_WINDOW_BUTTON, SP_WINDOW_SCROLL, SP_WINDOW_KEY, SP_WINDOW_FOCUS,
             SP_WINDOW_RESIZE, SP_WINDOW_CLOSE, SP_WINDOW_SHOWN, SP_WINDOW_HIDDEN, SP_WINDOW_DRAG_OVER, SP_MAC_DRAG_IN_ROOM, SP_MAC_DRAG_END:
            RoomWindows.shared.asked(what, id: id, a: a, b: b, c: c)
        case SP_FILES_OVER, SP_FILES_LEAVE, SP_FILES_DROP:
            RoomWindows.shared.askedFiles(what, id: id, a: a, b: b, text: text)
        case SP_RETURN_TO_DESKTOP:
            DispatchQueue.main.async { RoomTap.shared.hold(false) }
        case SP_SCREEN_SHOW:
            DispatchQueue.main.async { OwnScreen.shared.show() }
        case SP_SCREEN_HIDE:
            DispatchQueue.main.async { OwnScreen.shared.hide() }
        case SP_GLASSES_HELD:
            DispatchQueue.main.async { self.screen.glassesHeld() }
        case SP_LAUNCH:
            DispatchQueue.main.async { self.launch(path: text) }
        case SP_SYSTEM_SETTINGS:
            DispatchQueue.main.async { self.systemSettings(text) }
        case SP_HAPTIC:
            // The trackpad has three patterns and no strength of its own; .alignment, the
            // lightest, was too soft for crossing into an app (the owner, 2026-11-17: "too soft,
            // make it more"): a tick is the strongest, .levelChange, and an alert is two of them.
            DispatchQueue.main.async {
                let performer = NSHapticFeedbackManager.defaultPerformer
                switch a {
                case 1: performer.perform(.levelChange, performanceTime: .now)
                case 2:
                    performer.perform(.levelChange, performanceTime: .now)
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.12) {
                        performer.perform(.levelChange, performanceTime: .now)
                    }
                default: performer.perform(.generic, performanceTime: .now)
                }
            }
        case SP_NOTICE_PRESSED:
            if text == "reminder" {
                DispatchQueue.main.async { NotificationReminder.openSettings() }
            } else {
                DispatchQueue.main.async { Notices.shared.pressed() }
            }
        case SP_DESCRIBE:
            MacDescribe.describe(bundle: text, window: UInt32(a), request: id)
        case SP_FORCE_QUIT:
            // Every window of it goes, unsaved work with them: Y was held for five seconds.
            for app in NSRunningApplication.runningApplications(withBundleIdentifier: text) where app != .current {
                app.forceTerminate()
            }
        case SP_TYPE_TEXT:
            SpatiKeyTyping.type(json: text, request: id)
        case SP_MENU_OPEN:
            RoomWindows.shared.menu(of: id)
        case SP_MENU_CHOOSE:
            RoomWindows.shared.menuChosen(Int(a))
        case SP_MENU_BACK:
            RoomWindows.shared.menuBack()
        case SP_AUDIO_LIST:
            DispatchQueue.main.async { RoomSoundDevices.say() }
        case SP_AUDIO_CHOOSE:
            DispatchQueue.main.async { RoomSoundDevices.use(AudioDeviceID(id), input: a == 1) }
        case SP_BLUETOOTH_LIST:
            DispatchQueue.main.async { RoomBluetooth.say() }
        case SP_BLUETOOTH_DO:
            DispatchQueue.main.async { RoomBluetooth.act(text, number: id) }
        case SP_SAVED:
            print("saved \(text)")
        case SP_CLIPBOARD:
            // (By the run loop: `ClipboardSync.pasteboard(_:item:provideDataForType:)`.)
            CFRunLoopPerformBlock(CFRunLoopGetMain(), CFRunLoopMode.commonModes.rawValue) {
                guard let data = text.data(using: .utf8),
                      let said = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
                      let body = (said["host"] as? [String: Any])?["Clipboard"] as? [String: Any] else { return }
                self.pasteboard.fromHost(body)
            }
            CFRunLoopWakeUp(CFRunLoopGetMain())
        case SP_DESK_OPEN, SP_DESK_PICTURE, SP_DESK_TITLE, SP_DESK_SIZE, SP_DESK_CLOSE, SP_DESK_EMBED:
            DispatchQueue.main.async { DeskWindows.shared.asked(what, id: id, a: a, b: b, text: text) }
        default:
            break
        }
    }

    /// Open an application and bring its windows into the room, now and as it opens more.
    func launch(path: String) {
        let url = URL(fileURLWithPath: path)
        guard MacWindows.allowed(ask: true) else { print("launch: Screen Recording has not been allowed"); return }
        let bundle = Bundle(url: url)?.bundleIdentifier ?? ""
        NSWorkspace.shared.openApplication(at: url, configuration: NSWorkspace.OpenConfiguration()) { app, error in
            if let error { print("launch: \(url.lastPathComponent): \(error.localizedDescription)"); return }
            let id = app?.bundleIdentifier ?? bundle
            guard !id.isEmpty else { return }
            DispatchQueue.main.async {
                // (The glasses may have gone while it started: there is no room to bring it into.)
                guard Room.shared.inGlasses else { print("launch: \(id) has started, and the room has gone meanwhile; it is left on this Mac"); return }
                RoomWindows.shared.follow(bundle: id)
            }
        }
    }

    private func systemSettings(_ pane: String) {
        let address = pane == "bluetooth" ? "x-apple.systempreferences:com.apple.BluetoothSettings" : "x-apple.systempreferences:com.apple.wifi-settings-extension"
        if let url = URL(string: address) { NSWorkspace.shared.open(url) }
        RoomWindows.shared.follow(bundle: "com.apple.systempreferences")
    }

    // MARK: what it is told before it starts

    /// The room connects to hosts as this Mac, with the identity the app paired with: the same
    /// two files, in the place the compositor keeps its own.
    private func shareIdentity() {
        let from = NSString("~/Library/Application Support/Spatiand/identity").expandingTildeInPath
        let to = NSString("~/.config/spatiand").expandingTildeInPath
        try? FileManager.default.createDirectory(atPath: to, withIntermediateDirectories: true)
        for name in ["identity.cert", "identity.key"] {
            let source = from + "/" + name, link = to + "/" + name
            guard FileManager.default.fileExists(atPath: source), !FileManager.default.fileExists(atPath: link) else { continue }
            try? FileManager.default.createSymbolicLink(atPath: link, withDestinationPath: source)
        }
    }

    /// Where this Mac's applications are, for the launcher.
    static let applicationRoots = ["/Applications", "/System/Applications", NSString("~/Applications").expandingTildeInPath]

    /// The application folders, watched while the session runs, so one installed, removed or
    /// updated meanwhile is in the launcher (the compositor's `local_apps_changed`), as the
    /// Beam Pro's list follows the phone's installs. FSEvents, recursively; what comes within
    /// three seconds -- an installer writes thousands of files -- is one listing, and a listing
    /// that is the same as the last changes nothing in the room.
    private var applicationWatch: FSEventStreamRef?

    private func watchApplications() {
        guard applicationWatch == nil else { return }
        let changed: FSEventStreamCallback = { _, _, _, _, _, _ in
            // On the main queue, where the stream is scheduled; the listing itself is not.
            if Room.shared.running { Room.shared.relistApplications() }
        }
        guard let stream = FSEventStreamCreate(kCFAllocatorDefault, changed, nil, Self.applicationRoots as CFArray,
                                               FSEventStreamEventId(kFSEventStreamEventIdSinceNow), 3.0,
                                               FSEventStreamCreateFlags(kFSEventStreamCreateFlagNone)) else {
            print("launcher: the application folders cannot be watched; what is installed now shows at the next start")
            return
        }
        FSEventStreamSetDispatchQueue(stream, DispatchQueue.main)
        FSEventStreamStart(stream)
        applicationWatch = stream
        // **A folder that is not there yet is watched for**: FSEvents may never tell of what is
        // put in a folder made after the stream was. ~/Applications is often made later (by the
        // first application installed for this user only): the home folder itself, not what is
        // under it, is watched until it is there, and then the stream is made again with it.
        let mine = NSString("~/Applications").expandingTildeInPath
        if homeWatch == nil, !FileManager.default.fileExists(atPath: mine) {
            let fd = open(NSHomeDirectory(), O_EVTONLY)
            if fd >= 0 {
                let source = DispatchSource.makeFileSystemObjectSource(fileDescriptor: fd, eventMask: .write, queue: .main)
                source.setEventHandler { [weak self] in
                    guard let self, FileManager.default.fileExists(atPath: mine) else { return }
                    self.homeWatch?.cancel()
                    self.homeWatch = nil
                    guard self.applicationWatch != nil else { return }
                    self.unwatchApplications()
                    self.watchApplications()
                    if self.running { self.relistApplications() }
                }
                source.setCancelHandler { close(fd) }
                source.resume()
                homeWatch = source
            }
        }
    }

    private var homeWatch: DispatchSourceFileSystemObject?

    private func unwatchApplications() {
        homeWatch?.cancel()
        homeWatch = nil
        guard let stream = applicationWatch else { return }
        FSEventStreamStop(stream)
        FSEventStreamInvalidate(stream)
        FSEventStreamRelease(stream)
        applicationWatch = nil
    }

    /// Every application on this Mac, for the launcher: its name, its bundle, and its icon as a
    /// picture in a file, made once and again when the application is newer.
    private func listApplications() {
        told(Self.applications())
    }

    private func told(_ found: [Installed]) {
        sp_apps_begin()
        for app in found { sp_app(app.title, app.path, app.icon) }
        sp_apps_end()
        print("launcher: \(found.count) applications of this Mac")
    }

    /// **Listed again off the main thread**: eighty bundles and their icons, asked for every three
    /// seconds while an updater writes inside one, held the pointer and keys while they were
    /// read. One listing at a time; what changes during one is one more after it.
    private var relisting = false
    private var relistAgain = false

    private func relistApplications() {
        guard !relisting else { relistAgain = true; return }
        relisting = true
        DispatchQueue.global(qos: .utility).async {
            let found = Self.applications()
            DispatchQueue.main.async { [self] in
                relisting = false
                if running { told(found) }
                if relistAgain {
                    relistAgain = false
                    relistApplications()
                }
            }
        }
    }

    /// One application installed on this Mac: what it is called, where it is, its bundle's
    /// identifier where it has one, and its icon as a picture in a file.
    struct Installed {
        let title: String
        let path: String
        let bundle: String?
        let icon: String?
    }

    /// Every application installed on this Mac, by name: the room's launcher's list, and what
    /// this Mac as a host offers a session (`MacHost.sendCatalog`) -- one list, so that what can
    /// be started from the Mac's own room can be started from a Deck's.
    static func applications() -> [Installed] {
        let cache = NSString("~/Library/Caches/Spatiand/icons").expandingTildeInPath
        try? FileManager.default.createDirectory(atPath: cache, withIntermediateDirectories: true)
        var found: [(String, String)] = []
        var seen: Set<String> = []
        let roots = Self.applicationRoots
        func look(_ dir: String, depth: Int) {
            guard let names = try? FileManager.default.contentsOfDirectory(atPath: dir) else { return }
            for name in names.sorted() where !name.hasPrefix(".") {
                let path = dir + "/" + name
                if name.hasSuffix(".app") {
                    let title = FileManager.default.displayName(atPath: path).replacingOccurrences(of: ".app", with: "")
                    if seen.insert(title).inserted { found.append((title, path)) }
                } else if depth < 1 {
                    var isDir: ObjCBool = false
                    if FileManager.default.fileExists(atPath: path, isDirectory: &isDir), isDir.boolValue { look(path, depth: depth + 1) }
                }
            }
        }
        for root in roots { look(root, depth: 0) }
        return found.sorted(by: { $0.0.localizedCaseInsensitiveCompare($1.0) == .orderedAscending }).map { title, path in
            let bundle = Bundle(path: path)?.bundleIdentifier
            let key = (bundle ?? title).replacingOccurrences(of: "/", with: "_")
            let icon = cache + "/" + key + ".png"
            // Made again when the application is newer than its picture: one updated since (a new
            // icon), or copied while it was last looked at (the generic one, from a bundle
            // half there).
            if Self.modified(icon) < max(Self.modified(path), Self.modified(path + "/Contents/Info.plist")) { Self.writeIcon(of: path, to: icon) }
            return Installed(title: title, path: path, bundle: bundle, icon: FileManager.default.fileExists(atPath: icon) ? icon : nil)
        }
    }

    /// When a file was last changed; long ago when it is not there.
    static func modified(_ path: String) -> Date {
        ((try? FileManager.default.attributesOfItem(atPath: path))?[.modificationDate] as? Date) ?? .distantPast
    }

    static func writeIcon(of path: String, to file: String) {
        let image = NSWorkspace.shared.icon(forFile: path)
        let side = 128
        guard let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: side, pixelsHigh: side, bitsPerSample: 8, samplesPerPixel: 4,
                                         hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0) else { return }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
        image.draw(in: NSRect(x: 0, y: 0, width: side, height: side))
        NSGraphicsContext.restoreGraphicsState()
        // Whole or not at all: this is read by the room and, at the same moment, by the host's
        // catalogue, which lists on a queue of its own.
        try? rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: file), options: .atomic)
    }
}
