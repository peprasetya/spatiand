//  MacHost.swift — this Mac, as a computer other devices can use the windows of.
//
//  The same protocol the Linux host speaks, so a Deck or a Beam Pro shows a Mac's windows as it
//  shows any host's. Applications are what is running here; a session that "launches" one is
//  given that application's windows, and any it opens later. Each window is captured by
//  ScreenCaptureKit and encoded by the hardware as HEVC; a window that is not changing sends
//  nothing. The session's mouse, wheel and keys are posted back at the application, its clipboard
//  is this Mac's clipboard, and closing and resizing are done through Accessibility.
//
//  Needs Screen Recording (to capture) and Accessibility (to act). One device at a time, the
//  newest winning, and a device is served nothing until it has been paired.
//
//  What a Linux host does with what a session says, this does too (2026-12-06; docs/mac.md, "A
//  Mac host beside a Linux host", has the whole comparison): its limit is shared between the
//  windows by the same sum, windows are sent at the device's display's rate up to a limit of
//  the owner's, the buddy's microphone is a sound device here while an application listens
//  (`HostMicrophone`), the buddy's controller is one of this Mac's where macOS lets one be
//  made (`HostPad`), an application can be force-quit, and what the session held is let go of
//  when it leaves.

import AppKit
import CSpatiand
import ApplicationServices
import CoreMedia
import IOKit.pwr_mgt
import ScreenCaptureKit

final class MacHost {
    static let shared = MacHost()
    /// Where it listens: 47600 unless the owner chose another (the settings' *Port*, as a Linux
    /// host's `host.toml` has one); a test instance beside the real one says its own
    /// (`SPATIAND_HOST_PORT`).
    static var port: UInt16 {
        if let test = ProcessInfo.processInfo.environment["SPATIAND_HOST_PORT"].flatMap({ UInt16($0) }) { return test }
        let chosen = Defaults.store.object(forKey: "hostPort") as? Int ?? 47600
        return (1024...65535).contains(chosen) ? UInt16(chosen) : 47600
    }
    /// The port in the settings changed: listened on from now, which ends the session that is
    /// in (a Linux host uses a new port when it next starts; this one starts again at once).
    func portChanged() {
        guard running, listeningOn != Self.port else { return }
        print("host: listening on port \(Self.port) from now")
        stop()
        start()
    }
    private var listeningOn: UInt16 = 0
    /// The protocol's own version, which a session checks.
    private static let protocolVersion = 3

    private(set) var link: HostLink?
    private let clipboard = ClipboardSync()
    private(set) var attached = false
    /// What the status menu says.
    private(set) var status = "Off"
    var onChange: (() -> Void)?

    /// One window being shared.
    private final class Shared {
        let id: UInt16
        var info: MacWindowInfo
        /// Made anew when it is shown again after being away (`away(_:)`).
        var capture: MacCapture
        let lock = NSLock()
        var encoder: HostEncoder?
        var lastPixels: CVPixelBuffer?
        var wantsKey = true
        /// This Mac is locked: no picture of it is encoded or sent (under `lock`).
        var paused = false
        /// The room has put it away: it is not captured, and nothing of it is encoded or sent
        /// (under `lock`; `away(_:)`).
        var away = false
        /// macOS has ended its capture, and when it was last begun anew for that (`captureEnded`; on
        /// the main thread).
        var ended = false
        var begunAnew = Date.distantPast
        /// Its share of the host's limit, kbit/s, which its encoder is made with (under `lock`).
        var kbit: Int
        /// Which part of its pictures is the window, as the session was last told (under `lock`).
        var partSaid: CapturePart?
        init(id: UInt16, info: MacWindowInfo, kbit: Int) {
            self.id = id
            self.info = info
            self.kbit = kbit
            capture = MacCapture(info)
        }
    }

    private var shared: [UInt16: Shared] = [:]

    /// **A screen shown to the session stands for the windows on it**, as in the room
    /// (`RoomWindows`; the owner, 2026-11-11: "when screen is pulled to the room, make it as
    /// native mac, don't override mac behaviour"): a window opened on it is not sent as a
    /// stream of its own beside the screen it is already seen in, and one the session gives the
    /// keys is not made the Mac's active one for that alone -- only when it is pressed or
    /// scrolled in its own picture. One asked for from the list by hand is still shown.
    private func onSharedScreen(_ info: MacWindowInfo) -> Bool {
        // (Spatiand's settings are in no picture of a screen.)
        guard info.display == nil, info.pid != Self.me else { return false }
        let displays = sharedScreens()
        guard !displays.isEmpty else { return false }
        return Self.isOn(displays, MacWindows.bounds(info.windowID) ?? info.frame)
    }
    private func sharedScreens() -> Set<CGDirectDisplayID> { Set(shared.values.compactMap { $0.info.display }.compactMap { MacScreens.current($0) }) }
    /// Whether the device is shown Spatiand's virtual screen (`MacScreens`). On the main thread.
    var showsVirtualScreen: Bool { MacScreens.virtualDisplay.map { sharedScreens().contains($0) } ?? false }
    private static func isOn(_ displays: Set<CGDirectDisplayID>, _ frame: CGRect) -> Bool {
        var found: CGDirectDisplayID = 0
        var count: UInt32 = 0
        guard CGGetDisplaysWithPoint(CGPoint(x: frame.midX, y: frame.midY), 1, &found, &count) == .success, count > 0 else { return false }
        return displays.contains(found)
    }
    /// The sound of each application that has a window being shared, by bundle.
    private var sounds: [String: MacAudio] = [:]
    private var soundFailed: [String: Date] = [:]
    private var nextID: UInt16 = 1
    /// The applications a session has launched: their windows are shared, now and when they open.
    private var launched: Set<String> = []
    private var focus: UInt16?
    /// What a device using this Mac asked to be held to (the Mac's own "Video limit" does), if any.
    private var askedKbit: Int?
    /// The most this Mac sends, over all its windows: its own setting, as a Linux host's is its
    /// own (host.toml's max_kbit, 25 Mbit/s there too), and less where the device asked for less.
    private var kbit: Int {
        let own = Defaults.store.object(forKey: "hostMaxKbit") as? Int ?? 25_000
        return min(own, askedKbit ?? own)
    }
    /// The device's display's rate, in millihertz, as its `Hello` said: sixty until it says.
    private var sessionRefreshMhz = 60_000
    /// **The most pictures a second any window is sent at**: the device's display's rate, or the
    /// owner's limit where that is lower (the settings' *Most pictures a second*, 72 unless
    /// chosen) -- a Linux host's `max_fps`, applied the same way (its `pace::Rates::fps`). It was
    /// sixty whatever the device showed: the glasses' 72 got sixty pictures a second.
    private var rate: Int {
        let limit = min(max(Defaults.store.object(forKey: "hostMaxFps") as? Int ?? 72, 10), 120)
        return max(1, min(Int((Double(sessionRefreshMhz) / 1000).rounded()), limit))
    }
    /// `rate`, as the windows' captures and encoders were last told it (read off the main thread).
    private var rateNow = 60
    /// What is listened to while hosting, in place of a look every second (`start`).
    private var windowsHeard: Int?
    private var displaysHeard: Int?
    private var soundHeard: Int?
    private var screensHeard: [NSObjectProtocol] = []
    private var configWatch: FolderWatch?
    private var applicationsWatch: FolderWatch?
    private var lastCatalog = ""
    /// The keys and the mouse buttons the session has down, each with the window it went down in:
    /// let go of when the session says so, when that window goes and when the session leaves. On
    /// the main thread.
    private var hands = SessionHands()
    private var pairingTimer: Timer?
    private(set) var pairing = false
    /// The code shown while pairing is open, and the panel it is shown in. Shown here only.
    private(set) var pairingCode: String?
    private var pairingPanel: NSPanel?
    private var pairingText: NSTextField?
    /// The last press, when it was by the device's own clock.
    private var lastClick: (ms: UInt32, point: CGPoint, count: Int)?
    private var pressedButton: CGMouseButton = .left

    var running: Bool { link != nil }

    // MARK: starting and stopping

    func start() {
        guard link == nil else { return }
        // A test instance keeps an identity and a paired list of its own (`SPATIAND_HOST_DIR`).
        let dir = ProcessInfo.processInfo.environment["SPATIAND_HOST_DIR"] ?? NSString("~/Library/Application Support/Spatiand/identity").expandingTildeInPath
        guard let l = HostLink(identityDir: dir, port: Self.port) else {
            status = "Could not listen on port \(Self.port)"
            onChange?()
            return
        }
        link = l
        listeningOn = Self.port
        // **What an application here is played with and spoken into exists before any session
        // does**, as on a Linux host: a program reads its lists of controllers and microphones
        // once. The controller is made now, if macOS allows one (`HostPad`); the microphone is
        // a device of this Mac's once its driver is installed, and this only begins to hear
        // what a session sends for it (`HostMicrophone`).
        HostPad.shared.start()
        HostMicrophone.shared.start()
        // **A notification on this Mac goes to whoever is looking at it from a room.**
        // Read for as long as this Mac is a host, whether or not its own room is in the glasses
        // (`Notices.Reader`); said only to a session that is attached, and not while this Mac is
        // locked, when what it would say is said as a state (`sayHeld`).
        Notices.shared.onShown = { [weak self] text in
            guard let self, self.attached, !self.macLocked, text.isEmpty || Settings.notifications else { return }
            if !text.isEmpty { print("host: a notification here, said to the session") }
            self.bannerSaid = !text.isEmpty
            // (Its glance over, a question of macOS's that waits is said again: `asked`.)
            self.link?.say(["Notice": ["text": text.isEmpty ? self.question : text]])
        }
        // A banner the session pressed (`NoticePress`) opened an application: its windows are
        // the session's to see, as one it had started.
        Notices.shared.onOpened = { [weak self] bundle in
            guard let self, self.attached, self.pressedNotice != nil else { return }
            self.pressedNotice = nil
            print("host: the session pressed a notification; showing it the windows of \(bundle)")
            self.launched.insert(bundle)
            self.reconcile()
        }
        Notices.shared.start(for: .host)
        // (Asked now, not when it is first said: locked, Touch ID answers no.)
        _ = Self.unlockWords
        l.onJoined = { [unowned self] in joined($0) }
        l.onAttached = { [unowned self] in greet() }
        l.onSaid = { [unowned self] in said($0) }
        l.onLeft = { [unowned self] refused in left(refused) }
        l.onPairing = { [unowned self] in pairingNews($0) }
        // (Also what this link had still to say as it was stopped: nothing here is asked for it.)
        l.onLink = { MacLinks.shared.cameBack($0) }
        clipboard.send = { [weak l] in l?.say($0) }
        clipboard.start()
        if ProcessInfo.processInfo.environment["SPATIAND_HOST_TRUST_SELF"] != nil { l.trust(l.fingerprint) }
        status = "Waiting for a device"
        listen()
        onChange?()
    }

    /// **Told, not looked at every second** (the owner, 2026-12-08: "could it just check event
    /// based?"): the owner's list of devices and the settings when their folder changes (FSEvents);
    /// the windows when the Mac's windows or displays change (`WindowEvents`, `DisplayEvents`);
    /// the catalogue when an application starts or quits, or one is installed or removed; the
    /// microphone when a process begins or stops recording (`AudioEvents`).
    private func listen() {
        followRoster()
        WindowEvents.shared.start()
        windowsHeard = WindowEvents.shared.onWindows { [weak self] _ in
            DispatchQueue.main.async {
                guard let self, self.attached else { return }
                self.sendCatalog(force: false)
                self.reconcile()
            }
        }
        displaysHeard = DisplayEvents.subscribe { [weak self] _, _ in
            guard let self, self.attached else { return }
            self.reconcile()
        }
        soundHeard = AudioEvents.shared.subscribe { [weak self] in self?.microphoneLook() }
        screensAsleep = CGDisplayIsAsleep(CGMainDisplayID()) != 0
        if screensAsleep { sleeps += 1 }
        let centre = NSWorkspace.shared.notificationCenter
        screensHeard = [
            centre.addObserver(forName: NSWorkspace.screensDidSleepNotification, object: nil, queue: .main) { [weak self] _ in
                guard let self else { return }
                self.screensAsleep = true
                self.sleeps += 1
                self.handSeen = false
                self.followCurtain()
            },
            centre.addObserver(forName: NSWorkspace.screensDidWakeNotification, object: nil, queue: .main) { [weak self] _ in self?.screensWoke(after: 1) },
            // The last of an application has ended: the session is told, as by a Linux host, and what it kept
            // for it (its sound muted as its window closed) is over.
            centre.addObserver(forName: NSWorkspace.didTerminateApplicationNotification, object: nil, queue: .main) { [weak self] note in
                guard let self, self.attached, let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication,
                      let bundle = app.bundleIdentifier,
                      !NSRunningApplication.runningApplications(withBundleIdentifier: bundle).contains(where: { !$0.isTerminated && $0 != app }) else { return }
                self.link?.say(["Exited": ["app": bundle]])
            },
        ]
        Curtain.shared.onHand = { [weak self] what in
            guard let self else { return }
            print("host: a hand is at this Mac (\(what)); its screens are its own again")
            self.handSeen = true
            self.followCurtain()
        }
        let (shared, _) = Self.configFolders()
        try? FileManager.default.createDirectory(atPath: shared, withIntermediateDirectories: true)
        configWatch = FolderWatch([shared], latency: 1.0) { [weak self] in self?.configChanged() }
        if configWatch == nil { print("host: the settings folder cannot be watched; the owner's devices and settings are read when a device comes") }
        applicationsWatch = FolderWatch(Room.applicationRoots.filter { FileManager.default.fileExists(atPath: $0) }, latency: 3.0) { [weak self] in
            guard let self else { return }
            self.installedLooked = .distantPast
            self.sendCatalog(force: false)
        }
    }

    private func unlisten() {
        if let windowsHeard { WindowEvents.shared.cancel(windowsHeard) }
        if let displaysHeard { DisplayEvents.cancel(displaysHeard) }
        if let soundHeard { AudioEvents.shared.cancel(soundHeard) }
        windowsHeard = nil
        displaysHeard = nil
        soundHeard = nil
        for heard in screensHeard { NSWorkspace.shared.notificationCenter.removeObserver(heard) }
        screensHeard = []
        configWatch = nil
        applicationsWatch = nil
    }

    /// Where Spatiand's applications keep their settings, shared and this machine's own: as the
    /// Rust side has them (`spatiand_sync::default_folders`).
    static func configFolders() -> (shared: String, local: String) {
        let env = ProcessInfo.processInfo.environment
        let root: String
        if let named = env["SPATIAND_APPS_CONFIG"] {
            root = named
        } else if let xdg = env["XDG_CONFIG_HOME"], xdg.hasPrefix("/") {
            root = xdg + "/spatiand"
        } else {
            root = NSHomeDirectory() + "/.config/spatiand"
        }
        return (root + "/apps", root + "/local")
    }

    /// Something in the settings' folder changed: the owner's list of devices (a host paired or
    /// removed on another of them, written here by the settings' sync) and, to a session that
    /// keeps them, what changed in the settings.
    private func configChanged() {
        followRoster()
        tellConfig()
    }

    /// The buddy's microphone, asked for or let go of as an application here starts or stops
    /// recording from it.
    private func microphoneLook() {
        guard attached else { return }
        // **The buddy's microphone is asked for only while an application here records from
        // it**, and let go of when the last one stops (`HostMessage::Microphone`), as a Linux
        // host's graph watcher decides; never while this Mac is locked.
        if let wanted = HostMicrophone.shared.word(locked: macLocked) { link?.say(["Microphone": ["wanted": wanted]]) }
    }

    /// The hosts this Mac can use changed (`Hosts`): on the owner's list too.
    func hostsChanged() {
        DispatchQueue.main.async { if self.running { self.followRoster() } }
    }

    /// The microphone setting was turned on or off, or its driver put on this Mac.
    func microphoneSettingChanged() {
        HostMicrophone.shared.settingChanged(attached: attached)
        microphoneLook()
    }

    /// This Mac stops being a host: switched off in the menu or the settings, a new port, or the
    /// app ending (`App.giveEverythingBack`).
    func stop() {
        // **The device using it is told first** (`HostLink.stop`, a second at most when it does
        // not answer), as a Linux host tells it before anything else goes: there this Mac's windows
        // go at once and it is said to be stopping. Letting go of the link told it nothing, and
        // came only once the encoders had let go of the link too -- at a quit, never: the device
        // waited for the link to time out.
        link?.stop()
        Notices.shared.stop(for: .host)
        unlisten()
        closePairing()
        // **The settings' link of the session goes with it**, as when it leaves (`left`): the link is let go of
        // below and says nothing more, so the settings went on taking a session for linked, and the next
        // device's link was never begun (`sp_settings_linked` is called once per link).
        if settingsPeer { sp_settings_unlinked(UInt32(SP_SETTINGS_FROM_A_SESSION)) }
        settingsPeer = false
        detach()
        // What was shown is kept for as long as this Mac is a host, and no longer; nor what was launched,
        // whose windows went to the next session by themselves after the host was switched off and on.
        launched = []
        askedFor = []
        openedSince = []
        onlyAsked = []
        HostPad.shared.stop()
        link = nil
        status = "Off"
        onChange?()
    }

    /// This host's address as a person would give it to another device.
    var address: String { "\(ProcessInfo.processInfo.hostName):\(Self.port)" }
    var fingerprintShort: String { String((link?.fingerprint ?? "").prefix(8)) }

    // MARK: pairing

    /// Let a device that has never been here pair, for two minutes: a fresh code, shown here
    /// and only here, for the person to type on the device. A device that proves it is paired;
    /// nobody is asked to allow it (crates/spatiand-stream/src/pairing.rs).
    func openPairing() {
        guard let link, let code = link.openPairing(true) else { return }
        pairing = true
        pairingCode = code
        pairingTimer?.invalidate()
        pairingTimer = Timer.scheduledTimer(withTimeInterval: 120, repeats: false) { [weak self] _ in self?.closePairing() }
        // Printed for `--serve-host`, where whoever runs it is at this terminal; never logged.
        if CommandLine.arguments.contains("--serve-host") { print("pairing code \(code)") }
        showPairing("On the device, add this Mac (\(address)) and type the code\n\n\(Self.grouped(code))\n\nOnly a device that types it is paired. Keep it to yourself: a paired device can use this Mac's windows and ask its SpatiKey.")
        onChange?()
    }

    func closePairing() {
        link?.openPairing(false)
        pairing = false
        pairingCode = nil
        pairingTimer?.invalidate()
        pairingPanel?.close()
        pairingPanel = nil
        pairingText = nil
        onChange?()
    }

    private static func grouped(_ code: String) -> String {
        code.count == 6 ? "\(code.prefix(3)) \(code.suffix(3))" : code
    }

    /// The code, in a panel that stays up while pairing is open and does not stop anything else.
    private func showPairing(_ text: String) {
        if pairingPanel == nil {
            let label = NSTextField(wrappingLabelWithString: "")
            label.font = .systemFont(ofSize: 15)
            label.frame = NSRect(x: 20, y: 20, width: 380, height: 170)
            let panel = NSPanel(
                contentRect: NSRect(x: 0, y: 0, width: 420, height: 210),
                styleMask: [.titled, .utilityWindow], backing: .buffered, defer: false)
            panel.title = "Pairing a device"
            panel.contentView?.addSubview(label)
            panel.center()
            panel.level = .floating
            pairingPanel = panel
            pairingText = label
        }
        pairingText?.stringValue = text
        NSApp.activate(ignoringOtherApps: true)
        pairingPanel?.makeKeyAndOrderFront(nil)
    }

    /// What became of an attempt at the code.
    private func pairingNews(_ news: [String: Any]) {
        if let who = news["paired"] as? String {
            closePairing()
            followRoster()
            status = "Paired with \(who)"
            PairingUI.alert("Paired", "The device \(who) typed the code, and can use this Mac from now on.")
        } else if let wrong = news["wrong"] as? [String: Any] {
            let who = wrong["who"] as? String ?? "a device"
            let left = wrong["left"] as? Int ?? 0
            if let code = pairingCode {
                showPairing("A device (\(who)) did not give the right code; \(left) tries left.\n\nOn the device, type the code\n\n\(Self.grouped(code))")
            }
        } else if news["locked"] != nil {
            closePairing()
            PairingUI.alert("Pairing closed", "Three wrong codes were given, so pairing closed. Nothing was written down.")
        }
        onChange?()
    }

    private func joined(_ info: [String: Any]) {
        let known = info["known"] as? Bool ?? false
        let name = info["short"] as? String ?? "a device"
        status = known ? "Serving \(name)" : "A device is proving the code"
        followRoster()
        onChange?()
    }

    private func left(_ refused: Bool) {
        if settingsPeer { sp_settings_unlinked(UInt32(SP_SETTINGS_FROM_A_SESSION)) }
        settingsPeer = false
        detach()
        status = running ? "Waiting for a device" : "Off"
        onChange?()
    }

    // MARK: a session arrives

    /// Where it is written whether a device uses this Mac, for what is about to end Spatiand from outside:
    /// an install (tools/mac-in-use.sh reads it). Set by the app alone: a test host beside it
    /// (`--serve-host`) is not to write over what the app says.
    var useFile: String?

    /// Written as the app starts, as a device attaches and as it leaves, and at no other time. With this
    /// process's number: what one that ended badly left there says nothing.
    func sayUse() {
        guard let useFile else { return }
        let said = "pid \(ProcessInfo.processInfo.processIdentifier)\ndevice \(attached ? "attached \(Int(Date().timeIntervalSince1970))" : "none")\n"
        do {
            try FileManager.default.createDirectory(atPath: (useFile as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
            try said.write(toFile: useFile, atomically: true, encoding: .utf8)
        } catch {
            print("host: whether a device uses this Mac could not be written down: \(error.localizedDescription)")
        }
    }

    private func greet() {
        guard let link else { return }
        attached = true
        sayUse()
        stayAwake()
        openAtAttach = nil
        // **What was shown is shown again, whichever device this is** (`askedFor`, `openedSince` and
        // `launched` are kept): the one whose link dropped, or another that takes over. A Linux host
        // hands every open window to whoever comes, and here too every device let in is one of the
        // owner's. The rest is told from the start, as to one that was never here.
        passedOver = []
        untold = [:]
        kinds = [:]
        cameOn = [:]
        missed = [:]
        listingsFailed = 0
        offered = [:]
        // (Another device's clock.)
        lastClick = nil
        status = "In use"
        clipboard.connected = true
        link.say(["Welcome": ["version": Self.protocolVersion, "host": Host.current().localizedName ?? ProcessInfo.processInfo.hostName,
                              "reattached": !(launched.isEmpty && askedFor.isEmpty && openedSince.isEmpty), "reads_away": true]])
        // The buddy's microphone is this Mac's while the device is here; the session is asked
        // to send it once an application records from it (`tick`).
        HostMicrophone.shared.attached()
        // And this Mac is silent for as long, if its owner chose that.
        HostSpeakers.shared.use(attached: true, locked: macLocked)
        sendCatalog(force: true)
        // Locked: said as a state before anything else is, so the session's launcher and card
        // say what is waited for from the start.
        toldLocked = false
        toldNotAllowed = false
        unpictured = []
        question = ""
        bannerSaid = false
        if macLocked { sayHeld() }
        followCurtain()
        reconcile()
        microphoneLook()
        followRoster()
        onChange?()
    }

    /// The session has gone; the applications stay, and so does what it launched and what it was
    /// shown, for the next one (`greet`).
    private func detach() {
        // **Nobody is holding any of it any more**, as on a Linux host (`release_everything`,
        // `pads.rest()`): a button or a key the session had down when the link went stays down
        // for the Mac until something lets go of it, and a stick left pushed over walks on.
        releaseEverything()
        HostPad.shared.rest()
        HostMicrophone.shared.detached()
        HostSpeakers.shared.use(attached: false, locked: macLocked)
        sessionRefreshMhz = 60_000
        attached = false
        sayUse()
        stayAwake()
        followCurtain()
        // The next session is sent the catalogue whatever this one was sent.
        lastCatalog = ""
        // And is held to what it asks for, not to what this one did.
        askedKbit = nil
        clipboard.connected = false
        for s in shared.values { s.capture.invalidate(); s.encoder?.invalidate() }
        shared = [:]
        sayShown()
        for a in sounds.values { a.invalidate() }
        sounds = [:]
        focus = nil
    }

    /// **This Mac stays awake while a device uses it**: nobody touches the Mac itself, so its own
    /// clock may put it to sleep in the middle of a film watched on the device; and macOS slows down a
    /// program with no window of its own in front (App Nap), which is what this one is then. Said to
    /// macOS as the device attaches and taken back as it leaves. **Its screens may sleep** (the owner,
    /// 2026-12-30: "yes it may sleep"): nothing here keeps them on; what is done then is `followCurtain`'s.
    /// On the main thread.
    private func stayAwake() {
        if let awake { ProcessInfo.processInfo.endActivity(awake) }
        awake = nil
        guard attached else { return }
        awake = ProcessInfo.processInfo.beginActivity(options: [.userInitiated], reason: "A device is using this Mac\u{2019}s windows")
    }
    private var awake: NSObjectProtocol?

    /// **With the Mac's screens asleep there is no display** (CoreGraphics' list of the active ones is of
    /// those that are awake): a screen that is shown is in no list, and a capture may end, or not begin,
    /// for want of one ("Failed to find any displays or windows to capture"). The session's windows stay
    /// the session's meanwhile, with the picture they had, and are captured anew when the screens are awake
    /// again: each was closed on the device, and at best listed there after. The same for a capture that
    /// ends or does not begin while the Mac is locked (`macLocked`).
    private var screensAsleep = false
    /// Whether macOS captures nothing now. (Its word that the screens sleep may come after the captures' end.)
    private var nothingIsCaptured: Bool { macLocked || screensSleep }
    private var screensSleep: Bool { screensAsleep || CGDisplayIsAsleep(CGMainDisplayID()) != 0 }

    /// They are awake, or taken to be: what waited is seen to. After a moment, as the displays come back
    /// one after another, and not where they have gone to sleep again meanwhile.
    private func screensWoke(after seconds: Double) {
        let sleep = sleeps
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { [weak self] in
            guard let self, self.sleeps == sleep, self.screensAsleep else { return }
            self.screensAsleep = false
            self.soundFailed = [:]
            self.captureFailed = [:]
            Curtain.shared.lay()
            // **Every picture anew**: whether macOS ends a capture as the display sleeps, or leaves it standing
            // with no picture more, is not relied on; and a whole screen's begins with the curtain there to be
            // left out of it (`MacCapture.startScreen`).
            for s in self.shared.values where !s.away { s.ended = true }
            self.reconcile()
        }
    }
    /// How many times they have gone to sleep.
    private var sleeps = 0

    /// **A Mac that a device uses keeps its own screens dark** (the owner, 2026-12-31: "if a device connect to
    /// the Mac and wake it up, the display should not be wake up. Set the display in sleep"). macOS draws no
    /// window while the display sleeps, so it is not left asleep: screens that sleep as a device comes, or go
    /// to sleep while one is here, are woken under a black curtain and kept awake for as long as it is up;
    /// and sleep again as the device leaves, the host stops, the Mac is locked or the setting is turned off.
    /// A hand at the Mac takes the curtain away, and it does not come back before the screens have slept
    /// again. Screens that are awake as a device comes stay as they are. `CurtainRule` has all of it; this
    /// asks it, as any of that changes, and does what it says. On the main thread.
    ///
    /// Without the setting, or where a hand could not be seen (no Accessibility), there is no curtain, and the
    /// screens are woken by what the session does (`wokenByTheSession`).
    private func followCurtain() {
        let curtain = Curtain.shared
        var now = CurtainRule.Now(attached: attached, asleep: screensSleep, locked: macLocked, hand: handSeen, wanted: Settings.darkScreens)
        var step = CurtainRule.next(now, up: curtain.isUp)
        if step.up, !curtain.raise() {
            if !blindSaid { print("host: this Mac's screens are not kept dark: a hand at it could not be seen (Accessibility is not allowed)") }
            blindSaid = true
            now.wanted = false
            step = CurtainRule.next(now, up: false)
        }
        if !step.up { curtain.lower() }
        // (Kept from sleeping by themselves, which would end what the curtain is for.)
        if step.awake, lit == nil {
            lit = ProcessInfo.processInfo.beginActivity(options: [.userInitiated, .idleDisplaySleepDisabled], reason: "A device is using this Mac\u{2019}s windows, its own screens kept dark")
        } else if !step.awake, let lit {
            ProcessInfo.processInfo.endActivity(lit)
            self.lit = nil
        }
        if step.wake { wakeScreens() }
        if step.sleep { sleepScreens() }
    }
    private var handSeen = false
    private var blindSaid = false
    private var lit: NSObjectProtocol?

    /// The setting was turned on or off.
    func darkScreensChanged() { followCurtain() }

    /// As a hand on this Mac's own mouse or keys wakes them. (`nothingIsCaptured` ends with macOS's word of it,
    /// or here should it say nothing.)
    private func wakeScreens() {
        if wokenIn != sleeps || !screensAsleep {
            wokenIn = sleeps
            // (macOS's word of their sleeping may still be to come.)
            screensAsleep = true
            print("host: a device uses this Mac, whose screens are asleep: they are woken\(Curtain.shared.isUp ? ", under the curtain" : "")")
            screensWoke(after: 5)
        }
        IOPMAssertionDeclareUserActivity("A device is using this Mac\u{2019}s windows" as CFString, kIOPMUserActiveLocal, &wokenBy)
    }
    private var wokenIn = -1
    private var wokenBy = IOPMAssertionID(0)

    /// The session has pressed, typed or scrolled, or asked for something, with the screens asleep. Under the
    /// curtain they are asked awake again, should the first time have come to nothing. Without one this is
    /// what wakes them, once for each time they sleep, and macOS puts them to sleep again after its own time.
    private func wokenByTheSession() {
        followCurtain()
        if !Curtain.shared.isUp, screensAsleep, !handSeen, wokenIn != sleeps { wakeScreens() }
    }

    /// As they were before the curtain. macOS has no public call for it; `pmset` is its own program for the
    /// purpose. Not while the Mac's room is shown in the glasses, which would go dark as well.
    private func sleepScreens() {
        guard !Room.shared.screen.isShowing else {
            print("host: this Mac's screens are left awake: its room is in the glasses")
            return
        }
        print("host: this Mac's screens are put to sleep again")
        let program = Process()
        program.executableURL = URL(fileURLWithPath: "/usr/bin/pmset")
        program.arguments = ["displaysleepnow"]
        do { try program.run() } catch { print("host: this Mac's screens could not be put to sleep: \(error.localizedDescription)") }
    }

    /// Let go of the mouse buttons and the keys the session has down.
    private func releaseEverything(_ why: String = "the session left") { letGo(of: nil, why) }

    /// The same of what went down in one window, as it goes (`SessionHands`); nil is all of it.
    private func letGo(of window: UInt16?, _ why: String) {
        if window == nil || repeating?.window == window { stopRepeating() }
        let up = hands.letGo(of: window)
        guard !up.keys.isEmpty || !up.buttons.isEmpty else { return }
        print("host: \(why) with \(up.keys.count) key(s) and \(up.buttons.count) mouse button(s) down; let go of")
        for key in up.keys { MacInput.key(code: key.mac, flags: [], down: false, pid: key.pid) }
        for button in up.buttons { letGo(ofButton: button) }
    }

    /// A button let go of where the pointer is: a release is not a reason to move it.
    private func letGo(ofButton code: Int) {
        let button = Self.mouseButton(code)
        let type: CGEventType = button == .right ? .rightMouseUp : (button == .center ? .otherMouseUp : .leftMouseUp)
        let clicks = lastClick?.count ?? 1
        MacInput.real.async { MacInput.realMouse(type, button: button, at: CGEvent(source: nil)?.location ?? .zero, clicks: clicks) }
    }

    private static func mouseButton(_ code: Int) -> CGMouseButton { code == 0x111 ? .right : (code == 0x112 ? .center : .left) }

    // MARK: the catalogue

    private func runningApps() -> [NSRunningApplication] {
        NSWorkspace.shared.runningApplications.filter {
            $0.activationPolicy == .regular && $0.bundleIdentifier != nil && $0.processIdentifier != ProcessInfo.processInfo.processIdentifier
        }
    }

    private func icon(of app: NSRunningApplication) -> String? {
        guard let icon = app.icon else { return nil }
        let side = 64
        let image = NSImage(size: NSSize(width: side, height: side))
        image.lockFocus()
        icon.draw(in: NSRect(x: 0, y: 0, width: side, height: side))
        image.unlockFocus()
        guard let tiff = image.tiffRepresentation, let rep = NSBitmapImageRep(data: tiff),
              let png = rep.representation(using: .png, properties: [:]) else { return nil }
        return png.base64EncodedString()
    }

    /// What is installed on this Mac, looked at again when an application folder has changed
    /// (FSEvents), and what is running whenever that changes.
    private var installed: [Room.Installed] = []
    private var installedLooked = Date.distantPast
    private var catalogBusy = false
    private var catalogAgain = false
    private var lastRunning = ""

    /// **Every application this Mac can start, not only the ones running** (the owner,
    /// 2026-11-17, of a Deck's launcher that showed Claude and Finder and nothing else:
    /// "currently, only active app shown on deck"). The same list the Mac's own room's launcher
    /// has (`Room.applications`), by name, each under its bundle's identifier, which is what
    /// `Launch` names and `launch` opens; and whatever is running from somewhere else (an
    /// application run from a download folder), so that its windows can still be asked for.
    /// The list and its icons are read off the main thread: eighty bundles and their pictures.
    private func sendCatalog(force: Bool) {
        guard link != nil, attached else { return }
        // **One asked for while a listing is under way is done when it ends**: a session that
        // attaches again then was otherwise never sent the catalogue (its launcher stayed empty).
        guard !catalogBusy else { if force { catalogAgain = true }; return }
        let running = runningApps()
        let runningKey = running.compactMap { $0.bundleIdentifier }.sorted().joined(separator: ",")
        // (Read again when an application folder has changed: `applicationsWatch`.)
        let stale = installedLooked == .distantPast
        guard force || stale || runningKey != lastRunning else { return }
        lastRunning = runningKey
        let extra: [(id: String, name: String, icon: String?)] = running.compactMap { app in
            guard let id = app.bundleIdentifier else { return nil }
            return (id, app.localizedName ?? id, nil)
        }
        let known = installed
        let settings = openSettings != nil
        catalogBusy = true
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let apps = force || stale || known.isEmpty ? Room.applications() : known
            // (What Spatiand itself opens for a session: `launch`.)
            let own = settings ? Bundle.main.bundleIdentifier : nil
            var seen: Set<String> = []
            var list: [[String: Any]] = []
            for app in apps {
                guard let id = app.bundle, seen.insert(id).inserted else { continue }
                var entry: [String: Any] = ["id": id, "name": id == own ? "Spatiand Settings" : app.title, "exec": "open"]
                if let file = app.icon, let png = FileManager.default.contents(atPath: file) { entry["icon_png"] = png.base64EncodedString() }
                list.append(entry)
            }
            DispatchQueue.main.async {
                guard let self else { return }
                self.catalogBusy = false
                self.installed = apps
                if force || stale || known.isEmpty { self.installedLooked = Date() }
                // Running, and not in an application folder: after the others, by name.
                for app in extra.sorted(by: { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }) where seen.insert(app.id).inserted {
                    var entry: [String: Any] = ["id": app.id, "name": app.name, "exec": "open"]
                    if let found = running.first(where: { $0.bundleIdentifier == app.id }), let png = self.icon(of: found) { entry["icon_png"] = png }
                    list.append(entry)
                }
                let key = list.compactMap { $0["id"] as? String }.joined(separator: ",")
                if self.attached, force || key != self.lastCatalog {
                    self.lastCatalog = key
                    print("host: \(list.count) applications offered to the session")
                    self.link?.say(["Catalog": ["apps": list]])
                }
                if self.catalogAgain {
                    self.catalogAgain = false
                    self.sendCatalog(force: true)
                }
            }
        }
    }

    // MARK: the windows

    /// The windows that were open when the session attached; those opened while one was here, kept
    /// for the next (`greet`); and those that are not windows in their own right.
    private var openAtAttach: Set<CGWindowID>?
    private var openedSince: Set<CGWindowID> = []
    private var passedOver: Set<CGWindowID> = []
    /// What each window was told to be, a window in its own right or not (`MacWindows.ordinary`):
    /// asked once, and known when it comes back on the screen. One that is no window is forgotten as
    /// it goes, and asked about again.
    private var kinds: [CGWindowID: Bool] = [:]
    /// Windows whose kind could not be told yet, and since when.
    private var untold: [CGWindowID: Date] = [:]
    /// The programs being asked what their windows are, and whether the look for what they have
    /// answered is due (`ask`, `told`). All of this is touched on the main thread only.
    private var asking: Set<pid_t> = []
    private var toldDue = false
    private var againDue = false
    /// When each window on the screen was first seen there, and since when one the session has is not
    /// (`tabs`). On the main thread.
    private var cameOn: [CGWindowID: Date] = [:]
    private var missed: [CGWindowID: Date] = [:]
    /// Listings that failed one after another (`reconcile`).
    private var listingsFailed = 0
    /// Windows offered to the session and not yet asked for, by the number each was offered
    /// under; and the ones it has asked for, or one before it has, for as long as this Mac is a host.
    private var offered: [UInt16: MacWindowInfo] = [:]
    private var askedFor: Set<CGWindowID> = []
    /// Windows whose capture was stopped at this Mac, or that macOS will not have captured: listed
    /// in the session and shown only when it asks for them (`captureEnded`).
    private var onlyAsked: Set<CGWindowID> = []

    /// The owner's list, kept with the hosts this Mac can use: a host paired from any of their
    /// devices can be used from here, and one removed from any cannot (`followRoster`).
    /// What changed in the settings, to a session that keeps them, as its link has still to be told
    /// it: looked at as the folder changes, and as the Mac's own link to a host looks.
    func tellConfig() {
        if attached, settingsPeer { sayAll(settingsReplies(sp_settings_changed_on(UInt32(SP_SETTINGS_FROM_A_SESSION)))) }
    }

    private func followRoster() {
        guard let link else { return }
        let me = link.fingerprint
        DispatchQueue.global(qos: .utility).async {
            // Where it can be reached too: a host nobody has dialled yet is otherwise on every device's list with no address.
            sp_roster_note_host(me, Host.current().localizedName ?? "Mac", ProcessInfo.processInfo.hostName, Self.port)
            for host in Hosts.all { sp_roster_note(host.fingerprint, host.name, host.address, 0) }
            guard let raw = sp_roster_json() else { return }
            defer { sp_settings_free(raw) }
            let entries = ((try? JSONSerialization.jsonObject(with: Data(String(cString: raw).utf8))) as? [[String: Any]]) ?? []
            DispatchQueue.main.async {
                for entry in entries {
                    guard let fp = entry["fp"] as? String, fp != me else { continue }
                    let removed = (entry["removed_ms"] as? NSNumber)?.intValue ?? 0 != 0
                    let known = Hosts.all.first { $0.fingerprint.lowercased() == fp.lowercased() }
                    if removed, let known { Hosts.forget(known) }
                    let address = entry["address"] as? String ?? ""
                    if !removed, known == nil, !address.isEmpty {
                        let name = entry["name"] as? String ?? ""
                        Hosts.add(PairedHost(name: name.isEmpty ? address : name, address: address, fingerprint: fp))
                    }
                }
            }
        }
    }

    /// Share the windows of every application a session has launched, and stop sharing ones that have gone.
    /// Whether this Mac is locked. **macOS lets nothing capture its windows or make a screen while
    /// it is** (its own security, not to be got round), so a locked Mac offers nothing and says why,
    /// rather than opening each window, failing and opening it again every second -- which a
    /// session sees as windows that blink and never show. Set by the app (`locked(_:)` in main).
    var macLocked = false {
        didSet {
            guard macLocked != oldValue else { return }
            toldLocked = false
            stayAwake()
            followCurtain()
            // **Locked, nothing more of this Mac is sent**: no picture of a window already
            // shown (each paused, a key picture asked for at the unlock) and no sound (taken
            // again by `reconcile` once it is unlocked).
            for s in shared.values {
                let paused = macLocked
                // (Off the main thread, which must never wait for a window's lock; on one queue,
                // so that a lock and an unlock close together are taken in their order.)
                pauseQueue.async { s.lock.lock(); s.paused = paused; s.wantsKey = true; s.lock.unlock() }
            }
            microphoneLook()
            // (Locked, the device hears nothing of this Mac: it has its own output back until it is unlocked.)
            HostSpeakers.shared.use(attached: attached, locked: macLocked)
            if macLocked {
                // What the session has down is let go of: nothing it says is done from now on, its
                // releases neither.
                releaseEverything("this Mac was locked")
                for a in sounds.values { a.invalidate() }
                sounds = [:]
                sayHeld()
            } else {
                // **Said, and at once**: whoever unlocked it did so with a finger on this Mac's
                // sensor, and the session they came from showed nothing of it having been taken.
                print("host: this Mac is unlocked; the session is told, and shown what it asked for meanwhile")
                if attached { link?.say(["Held": "No"]) }
                reconcile()
            }
        }
    }
    private var toldLocked = false
    private let pauseQueue = DispatchQueue(label: "host-pause")

    /// How this Mac is unlocked, for the session to say: with a finger where it has a sensor a
    /// finger is enrolled on. Asked once, before it is ever locked (locked, the answer is no).
    private static let unlockWords: String = SpatiKeyGuard.canTouch() ? "Touch ID or its password" : "its password"

    /// This Mac is locked: the session is told so as a state (`Held`), which it shows for as
    /// long as it lasts and says the end of, and in a notice as well, which is all a session
    /// built before `Held` understands (one that knows `Held` passes the notice over).
    private func sayHeld() {
        guard attached, let link else { return }
        toldLocked = true
        print("host: this Mac is locked; the session is told its windows wait until it is unlocked")
        link.say(["Held": ["Locked": ["unlock": Self.unlockWords]]])
        link.say(["Notice": ["text": "\(Host.current().localizedName ?? "This Mac") is locked: unlock it to use its windows here."]])
    }

    /// **What macOS does not allow Spatiand here is said to the session, once**: without Screen
    /// Recording its applications are listed and nothing of them ever opens, and without Accessibility
    /// nothing can be pressed or typed, and neither said why. macOS is only asked whether it is
    /// allowed, which puts no question up (`ask: false`); the menu here has both to be allowed.
    private func sayNotAllowed() {
        guard !toldNotAllowed, let link else { return }
        toldNotAllowed = true
        let show = MacWindows.allowed(ask: false), act = MacInput.allowed(ask: false)
        guard !show || !act else { return }
        print("host: the session is told what is not allowed here:\(show ? "" : " Screen Recording")\(act ? "" : " Accessibility")")
        let what = show ? "may not be clicked or typed into" : (act ? "may not show its windows" : "may not show its windows, nor be clicked or typed into")
        let how = show ? "Allow Accessibility" : (act ? "Allow Screen Recording" : "Allow Screen Recording, then Allow Accessibility")
        link.say(["Notice": ["text": "\(Host.current().localizedName ?? "This Mac") \(what)\nAt that Mac, in Spatiand\u{2019}s menu: \(how)"]])
    }
    private var toldNotAllowed = false

    /// Whether the session has pressed a notification's card and what that opens is awaited.
    private var pressedNotice: UUID?

    /// Windows whose capture macOS refused, and when: not asked for again on their own until a
    /// while has passed, as the sound's (`soundFailed`).
    private var captureFailed: [CGWindowID: Date] = [:]

    private func reconcile() {
        guard attached else { return }
        if macLocked {
            if !toldLocked { sayHeld() }
            return
        }
        sayNotAllowed()
        guard MacWindows.allowed(ask: false) else { return }
        let own = settingsNumber
        Task { [weak self] in
            let listing = await MacWindows.listing(own: own)
            await MainActor.run {
                if let listing { self?.asked(listing.unpictured) }
                self?.apply(listing?.windows, left: listing?.left ?? [])
            }
        }
    }

    /// **A question of macOS's that no capture is given is told of in words** (Touch ID, a password:
    /// `MacWindows.listed`), the ones this Mac's own room has for it (`RoomWindows.rescan`): it waits
    /// on an answer that only somebody at the Mac can give. Said as it comes, again after a
    /// notification has had its glance, and taken away as it goes. (The device shows what it is told
    /// for some seconds; the room, for as long as the question is there.)
    private func asked(_ asks: [MacWindows.Unpictured]) {
        guard attached, !macLocked, let link, asks.map(\.id) != unpictured else { return }
        let first = asks.first?.id, before = unpictured.first
        unpictured = asks.map(\.id)
        question = asks.first.map(MacWindows.words(for:)) ?? ""
        guard first != before, !bannerSaid else { return }
        print("host: \(asks.isEmpty ? "the question that no capture was given has gone" : "macOS asks something that it gives to no capture; the session is told in words")")
        link.say(["Notice": ["text": question]])
    }
    private var unpictured: [CGWindowID] = []
    private var question = ""
    /// A notification's words were said to the session, and not its going.
    private var bannerSaid = false

    /// **Spatiand's settings, used from the device** (its limit, its rate, its port): a Linux host's are
    /// the first of its applications, and here they could be reached at the Mac alone. The one window
    /// of Spatiand's own that a session is offered, while it is open, like any other, and what
    /// "Spatiand Settings" in its list opens. By its number and nothing wider: the pairing code is
    /// shown at the Mac and only there, in a panel of its own, and no question of Spatiand's is
    /// offered either. All on the main thread.
    func settingsWindow(_ id: CGWindowID?) {
        settingsNumber = id
        guard attached else { return }
        reconcile()
        // (No news comes of this program's own windows, and one just opened may not be listed yet.)
        if id != nil { lookAgainSoon(after: 0.3) }
    }
    private var settingsNumber: CGWindowID?
    /// Opens them: the app's, where there is one (`--serve-host` has none).
    var openSettings: (() -> Void)?
    private static let me = ProcessInfo.processInfo.processIdentifier

    /// Another look in a second, for what one could not settle; one, however often it is asked for.
    private func lookAgainSoon(after seconds: Double = 1) {
        guard !againDue else { return }
        againDue = true
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { [weak self] in self?.againDue = false; self?.reconcile() }
    }

    /// Whether this is a window in its own right, where that is known: nil is to be asked (`ask`).
    private func kind(of info: MacWindowInfo) -> Bool? {
        // (A dialog is one by its level, and its program, which may wait for it, is not asked; nor is
        // one of macOS's that asks something, or Spatiand's own.)
        kinds[info.windowID] ?? (info.layer == MacWindowRule.modalPanel || info.prompt || info.pid == Self.me ? true : nil)
    }

    /// Ask what these windows are of the programs whose they are (Accessibility). **Off the main
    /// thread, and each program by itself**: one that hangs takes half a second for each of its
    /// windows, and the pointer, the keys and this Mac's own room stood still for all of it.
    private func ask(_ windows: [MacWindowInfo]) {
        for (pid, its) in Dictionary(grouping: windows, by: { $0.pid }) where asking.insert(pid).inserted {
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                let answers = its.map { (info: $0, kind: MacWindows.ordinary($0)) }
                DispatchQueue.main.async { self?.told(answers, by: pid) }
            }
        }
    }

    private func told(_ answers: [(info: MacWindowInfo, kind: Bool?)], by pid: pid_t) {
        asking.remove(pid)
        for (info, kind) in answers {
            // **Not known yet**: asked again in a moment, as in the room (`RoomWindows.rescan`).
            // Taken for no window at its first look, a window just opened never came.
            let first = untold[info.windowID]
            if kind == nil, Date().timeIntervalSince(first ?? Date()) <= (info.layer > 0 ? 1.5 : 8) {
                lookAgainSoon()
                guard first == nil else { continue }
                untold[info.windowID] = Date()
            } else {
                untold[info.windowID] = nil
                kinds[info.windowID] = kind ?? false
                if kind != true { MacWindows.isNoWindow(info) }
            }
            // (One look for all that answer together, as a session attaches.)
            if !toldDue {
                toldDue = true
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in self?.toldDue = false; self?.reconcile() }
            }
        }
    }

    /// `left`: what is on the screen and `listed` was given nothing of (`MacWindows.listing`).
    private func apply(_ listed: [MacWindowInfo]?, left: Set<CGWindowID>) {
        // (A listing asked for just before this Mac was locked shares nothing new.)
        guard attached, !macLocked, let link else { return }
        // **A listing that failed is not a listing of nothing**: every window shown was closed by
        // one. All stays as it is, and it is asked for again in a second -- a few times, then when
        // the Mac next says that something changed.
        guard let listed else {
            listingsFailed += 1
            if listingsFailed == 1 { print("host: macOS gave no list of its windows; the session's stay as they are") }
            if listingsFailed <= 5 { lookAgainSoon() }
            return
        }
        listingsFailed = 0
        // A window of the session's that is on the screen is still there, though this list came
        // back without it.
        let given = Set(listed.map(\.windowID))
        let known = Array(offered.values) + shared.values.map(\.info)
        let there = listed + known.filter { $0.display == nil && !given.contains($0.windowID) && left.contains($0.windowID) }
        // This Mac's screens with its windows: each a thing that can be shown, and none of
        // them shown until it is asked for.
        let screens = MacScreens.list(excluding: nil)
        let here = Set((there + screens).map(\.windowID))
        // **What was open when the session attached waits to be asked for; what is opened while
        // it is attached is shared at once**, whichever application's it is -- as in the room.
        openAtAttach = openAtAttach ?? here.union(left)
        // Another tab chosen is the same window: seen to before anything is taken for new or for gone.
        var unknown: [MacWindowInfo] = []
        let (waits, kept) = tabs(there, here: here, unknown: &unknown)
        let windows = there.filter { !waits.contains($0.windowID) }
        let list = windows + screens
        let before = openAtAttach ?? []
        // **What is already open on this Mac is offered**: in the session's list of windows,
        // put away, each to be asked for. Nothing of them is captured or sent until then.
        // **Whenever it is on the screen and not in that list**, not when the session attaches
        // alone: hidden, minimised or on another space, a window goes off the list, and one shown
        // again was never offered again.
        for info in windows where !askedFor.contains(info.windowID) {
            // (Nor what is to be shown: what an application the session started has, and what was opened
            // while an earlier session was here; and what macOS asks.)
            guard onlyAsked.contains(info.windowID)
                    || before.contains(info.windowID) && !info.prompt && !launched.contains(info.bundle) && !openedSince.contains(info.windowID) else { continue }
            if offered.values.contains(where: { $0.windowID == info.windowID }) || shared.values.contains(where: { $0.info.windowID == info.windowID }) { continue }
            guard let isWindow = kind(of: info) else { unknown.append(info); continue }
            guard isWindow else { continue }
            let id = nextID
            nextID = nextID == UInt16.max ? 1 : nextID + 1
            offered[id] = info
            link.say(["Offered": ["window": Int(id), "title": info.title.isEmpty ? info.app : info.app + " \u{2014} " + info.title]])
        }
        // A screen is offered whenever it is neither on offer nor being shown: when the session
        // attaches, when a display is plugged in, and again when one that was shown is closed.
        for info in screens where !askedFor.contains(info.windowID) && !offered.values.contains(where: { $0.windowID == info.windowID })
            && !shared.values.contains(where: { $0.info.windowID == info.windowID }) {
            let id = nextID
            nextID = nextID == UInt16.max ? 1 : nextID + 1
            offered[id] = info
            link.say(["OfferedScreen": ["window": Int(id), "title": info.title]])
        }
        // An offered window that has closed is off the list.
        for (id, info) in offered where !screensAsleep && !here.contains(info.windowID) && !kept.contains(info.windowID) {
            offered[id] = nil
            link.say(["Closed": ["window": Int(id)]])
        }
        // (**What macOS asks is shown at once**, though it was there when the session attached: it waits
        // on an answer, and the Mac's own screen is not seen from the device. As in the room.)
        for info in windows where (info.prompt || !before.contains(info.windowID)) && !openedSince.contains(info.windowID) && !passedOver.contains(info.windowID) {
            switch kind(of: info) {
            case true?: openedSince.insert(info.windowID)
            case false?: passedOver.insert(info.windowID)
            case nil: unknown.append(info)
            }
        }
        ask(unknown)
        untold = untold.filter { here.contains($0.key) }
        kinds = kinds.filter { $0.value || here.contains($0.key) }
        if !screensAsleep { openedSince.formIntersection(here.union(left).union(kept)) }
        passedOver.formIntersection(here)
        // A screen the session has asked for before its windows: what is on it is seen there
        // (`onSharedScreen`), also where all of them come back at once.
        for info in screens where askedFor.contains(info.windowID) && !shared.values.contains(where: { $0.info.windowID == info.windowID }) { share(info) }
        let refusedLately = { (id: CGWindowID) in Date().timeIntervalSince(self.captureFailed[id] ?? .distantPast) < 30 }
        // An application's that the session started: those there were, and one opened since as soon as
        // it is known to be a window or its program has been asked and could not say yet.
        let started = { (info: MacWindowInfo) in
            self.launched.contains(info.bundle) && !self.passedOver.contains(info.windowID)
                && (before.contains(info.windowID) || self.untold[info.windowID] != nil)
        }
        let wanted = list.filter {
            askedFor.contains($0.windowID)
                || !onlyAsked.contains($0.windowID) && !refusedLately($0.windowID) && (started($0) || openedSince.contains($0.windowID))
                    // On a screen the session is shown, it is seen there already.
                    && !onSharedScreen($0)
        }
        let byWindow = Dictionary(uniqueKeysWithValues: wanted.map { ($0.windowID, $0) })
        // Gone. (Not told from a list made while the screens are asleep: `screensAsleep`.)
        for s in shared.values where !screensAsleep && byWindow[s.info.windowID] == nil && !kept.contains(s.info.windowID) { gone(s) }
        // New, and retitled.
        for info in wanted {
            if let existing = shared.values.first(where: { $0.info.windowID == info.windowID }) {
                if existing.info.title != info.title {
                    existing.info = info
                    link.say(["Retitled": ["window": Int(existing.id), "title": info.title]])
                }
                // (One the room has put away is captured when it is back: `away(_:)`.)
                if existing.ended, !existing.away, !screensAsleep {
                    print("host: window \(existing.id) (\(info.app)) is still open: captured anew")
                    existing.capture.invalidate()
                    existing.capture = MacCapture(existing.info)
                    existing.begunAnew = Date()
                    capture(existing)
                }
                continue
            }
            share(info)
        }
        sayShown()
        // Sound for the applications with a window, and none for the ones that have none left. (Nor
        // for Spatiand's own: what it plays is another computer's.)
        let bundles = Set(shared.values.filter { $0.info.pid != Self.me }.map { $0.info.bundle })
        // A screen's sound is everything but the applications that have streams of their own:
        // taken again when which those are changes.
        let apart = bundles.subtracting([MacScreens.bundle])
        if let screen = sounds[MacScreens.bundle], apart != screenSoundApart { screen.invalidate(); sounds[MacScreens.bundle] = nil }
        screenSoundApart = apart
        for (bundle, a) in sounds where !bundles.contains(bundle) { a.invalidate(); sounds[bundle] = nil }
        for bundle in bundles where sounds[bundle] == nil && Date().timeIntervalSince(soundFailed[bundle] ?? .distantPast) > 30 {
            listen(to: bundle)
        }
        // Each window's share of the limit follows what the windows are now.
        rebudget()
    }

    /// **A tab is not another window** (`MacWindows.isTab`, the room's own rule): another one chosen in
    /// Finder, Terminal or TextEdit closed the window on the device and opened one somewhere else, with
    /// what was held down in it let go of. What takes the place of a window the session has is that
    /// window from now on (`becomes`), shown or only listed.
    ///
    /// The one that goes and the one that comes need not be in one listing. So one that has just come
    /// where another of its program's still is waits for one more look (`waits`: neither offered nor
    /// shown yet), as does one its program is asked about; and one that has gone from the screen, and
    /// not from the Mac, is kept for as long (`kept`). The room asks the program whether it still counts
    /// the one that went; not here, where nothing may wait for a program.
    private func tabs(_ there: [MacWindowInfo], here: Set<CGWindowID>, unknown: inout [MacWindowInfo]) -> (waits: Set<CGWindowID>, kept: Set<CGWindowID>) {
        let now = Date()
        cameOn = cameOn.filter { here.contains($0.key) }
        for info in there where cameOn[info.windowID] == nil { cameOn[info.windowID] = now }
        func had() -> [MacWindowInfo] { (shared.values.map(\.info) + offered.values).filter { $0.display == nil } }
        var waits: Set<CGWindowID> = [], kept: Set<CGWindowID> = []
        for info in there {
            // (Just come on the screen, or its program still asked what it is.)
            let since = now.timeIntervalSince(cameOn[info.windowID] ?? now)
            guard since < 3 || untold[info.windowID] != nil else { continue }
            let isNew = !had().contains { $0.windowID == info.windowID }
            if let was = had().first(where: { !here.contains($0.windowID) && MacWindows.isTab(info, at: info.frame, of: $0, stillThere: false) }) {
                // Shown already, taken for a new window while the other was still there: put right now.
                let shown = { (id: CGWindowID) in self.shared.values.contains { $0.info.windowID == id } }
                guard isNew || shown(info.windowID) && shown(was.windowID) else { continue }
                switch kind(of: info) {
                case true?: becomes(was, info)
                case false?: break
                case nil:
                    unknown.append(info)
                    waits.insert(info.windowID)
                    kept.insert(was.windowID)
                }
            } else if isNew, since < 0.25, had().contains(where: { MacWindows.isTab(info, at: info.frame, of: $0, stillThere: false) }) {
                waits.insert(info.windowID)
                lookAgainSoon(after: 0.3)
            }
        }
        var missing: [CGWindowID: Date] = [:]
        for was in had() where !here.contains(was.windowID) && !kept.contains(was.windowID) {
            let first = missed[was.windowID] ?? now
            missing[was.windowID] = first
            guard now.timeIntervalSince(first) < 0.25, MacWindows.bounds(was.windowID) != nil else { continue }
            kept.insert(was.windowID)
            lookAgainSoon(after: 0.3)
        }
        missed = missing
        return (waits, kept)
    }

    /// The window the session has as `was` is now this one of the Mac's: under its number, at its place
    /// on the device, with what is held down in it held.
    private func becomes(_ was: MacWindowInfo, _ info: MacWindowInfo) {
        print("host: \(info.app) has another tab in front (\(info.windowID), it was \(was.windowID)); it is the same window")
        if let own = shared.values.first(where: { $0.info.windowID == info.windowID }) { gone(own) }
        // What the one was to the session, the other is.
        if askedFor.remove(was.windowID) != nil { askedFor.insert(info.windowID) }
        if openedSince.remove(was.windowID) != nil { openedSince.insert(info.windowID) }
        if onlyAsked.remove(was.windowID) != nil { onlyAsked.insert(info.windowID) }
        if openAtAttach?.contains(was.windowID) ?? false { openAtAttach?.insert(info.windowID) }
        if let s = shared.values.first(where: { $0.info.windowID == was.windowID }) {
            s.capture.invalidate()
            s.info = info
            s.capture = MacCapture(info)
            // (One the room has put away is captured when it is back: `away(_:)`.)
            if !s.away { capture(s) }
            link?.say(["Retitled": ["window": Int(s.id), "title": info.title]])
        } else if let id = offered.first(where: { $0.value.windowID == was.windowID })?.key {
            offered[id] = info
            link?.say(["Offered": ["window": Int(id), "title": info.title.isEmpty ? info.app : info.app + " \u{2014} " + info.title]])
        }
    }

    /// The session has this window no longer: it has closed, or is not to be captured.
    private func gone(_ s: Shared) {
        guard shared[s.id] === s else { return }
        s.capture.invalidate()
        s.encoder?.invalidate()
        shared[s.id] = nil
        letGo(of: s.id, "window \(s.id) has gone")
        link?.say(["Closed": ["window": Int(s.id)]])
        if focus == s.id { focus = nil }
    }

    /// **macOS has ended the capture of a window**: most often the window has closed, which the next
    /// listing says. One that is still open was left with a picture that stood still for good: it is
    /// captured anew (`apply`). Not where somebody at this Mac stopped it (macOS's own menu for what
    /// is being shared), nor one that ends again within ten seconds: that window goes back into the
    /// session's list, as in the Mac's own room, and is shown when it is asked for. On the main thread.
    private func captureEnded(_ s: Shared) {
        guard shared[s.id] === s else { return }
        let stopped = (s.capture.endedWith as? SCStreamError)?.code == .userStopped
        print("host: the capture of window \(s.id) (\(s.info.app)) has ended\(stopped ? ", stopped at this Mac" : ""): \(s.capture.endedWith.map { "\($0)" } ?? "its window has gone")")
        if !stopped, nothingIsCaptured {
            s.ended = true
            return
        }
        if stopped || Date().timeIntervalSince(s.begunAnew) < 10 {
            askedFor.remove(s.info.windowID)
            onlyAsked.insert(s.info.windowID)
            gone(s)
        } else {
            s.ended = true
        }
        reconcile()
    }

    /// What is a window of its own in the session is not part of another's picture (`MacCapture`).
    private var shownSaid: Set<CGWindowID> = []
    private func sayShown() {
        let ids = Set(shared.values.filter { $0.info.display == nil }.map(\.info.windowID))
        guard ids != shownSaid else { return }
        shownSaid = ids
        MacWindows.setShown(ids, by: "host")
        for s in shared.values { s.capture.lookSoon() }
    }

    /// Something was pressed or typed in a window: what may hang by its program's is looked at.
    private func lookBeside(_ info: MacWindowInfo) {
        for s in shared.values where s.info.pid == info.pid && s.info.display == nil { s.capture.lookSoon() }
    }

    private func share(_ info: MacWindowInfo) {
        guard let link else { return }
        // Under the number it was offered with, if it was: that is the one the session knows.
        let id: UInt16
        if let was = offered.first(where: { $0.value.windowID == info.windowID })?.key {
            id = was
            offered[was] = nil
        } else {
            id = nextID
            nextID = nextID == UInt16.max ? 1 : nextID + 1
        }
        // (An even part until its first picture says how big it is: `rebudget`.)
        let s = Shared(id: id, info: info, kbit: max(1_500, kbit / (shared.count + 1)))
        shared[id] = s
        let scale = info.display != nil ? 1 : NSScreen.screens.first { $0.frame.intersects(info.frame) }?.backingScaleFactor ?? 2
        link.say(["Opened": ["window": Int(id), "app": info.bundle, "title": info.display != nil ? "Screen \u{2014} " + info.title : (info.prompt && info.title.isEmpty ? info.app : info.title),
                             "width": Int(info.frame.width * scale), "height": Int(info.frame.height * scale), "parent": NSNull()]])
        // **Its application's menus are offered**: they are on this Mac's menu bar, which the
        // session cannot see, so its title bar there gets a menu button that reads them out
        // through this host (`menu(_:)`). A screen is no one application's; one with no menu
        // bar of its own (an accessory) has none to offer.
        if info.display == nil, NSRunningApplication(processIdentifier: info.pid)?.activationPolicy == .regular {
            link.say(["Menu": ["Offered": ["window": Int(id)]]])
        }
        capture(s)
    }

    /// Capture a window being shared: as it is shared, and again when it is shown after being away.
    private func capture(_ s: Shared) {
        let info = s.info
        s.ended = false
        s.capture.setRate(rate)
        // A screen's picture is in its own pixels, which are not always two to a point.
        // **A screen is sent at the size it looks**, not at the size macOS draws it before
        // scaling it down: 1792 across and not 3584. That is what is seen on it, at a
        // quarter of the pixels to encode, send and decode.
        s.capture.pointsOnly = info.display != nil
        s.capture.onFrame = { [weak self, weak s] pixels, micros in
            guard let self, let s else { return }
            self.frame(s, pixels, micros)
        }
        s.capture.onEnded = { [weak self, weak s, weak capture = s.capture] in
            DispatchQueue.main.async {
                guard let self, let s, s.capture === capture else { return }
                self.captureEnded(s)
            }
        }
        // Moved or sized, and stopped: kept where the pointer can use all of it. (Not one on a
        // screen the session is shown: there it can be reached wherever it is put.)
        if info.display == nil {
            s.capture.onSettled = { [weak self] in
                DispatchQueue.main.async {
                    guard let self, self.attached, !self.onSharedScreen(info) else { return }
                    // (Its program is asked, and waited for: not on this thread.)
                    DispatchQueue.global(qos: .userInitiated).async { MacWindows.keepWithinReach(info) }
                }
            }
        }
        let capture = s.capture
        Task { [weak self] in
            do { try await capture.start() } catch {
                await MainActor.run { self?.couldNotCapture(s, capture, error) }
            }
        }
    }

    private func couldNotCapture(_ s: Shared, _ capture: MacCapture, _ error: Error) {
        print("host: could not capture \(s.info.app): \(error)")
        // (Not where another capture of it has taken this one's place, nor where the session has left
        // meanwhile: the window is still one to show the next.)
        guard s.capture === capture, shared[s.id] === s else { return }
        if nothingIsCaptured {
            s.ended = true
            return
        }
        gone(s)
        // Not asked for again by itself: a refused capture asked for every tick is a
        // window that blinks on the session's side. Asked for again, it is tried again.
        askedFor.remove(s.info.windowID)
        captureFailed[s.info.windowID] = Date()
        // (Back in the session's list, if it was there.)
        reconcile()
    }

    private var screenSoundApart: Set<String> = []

    private func listen(to bundle: String) {
        let audio = MacAudio(bundle: bundle, apart: screenSoundApart)
        sounds[bundle] = audio
        audio.onSound = { [weak self] pcm in self?.link?.audio(app: bundle, channels: 2, pcm) }
        // **Taken up again when macOS ends it** -- the display it was captured by gone, most often: it was only
        // forgotten, and a film went on without its sound until some window of the Mac's next changed. One
        // that ends as soon as it has begun waits, as one that would not begin does (`soundFailed`).
        let begun = Date()
        audio.onEnded = { [weak self, weak audio] in
            guard let self, let audio, self.sounds[bundle] === audio else { return }
            print("host: macOS has ended the capture of the sound of \(bundle)")
            self.sounds[bundle] = nil
            if Date().timeIntervalSince(begun) < 10 { self.soundFailed[bundle] = Date() }
            self.reconcile()
        }
        Task {
            do { try await audio.start() } catch {
                await MainActor.run {
                    print("host: could not capture the sound of \(bundle): \(error)")
                    self.soundFailed[bundle] = Date()
                    if self.sounds[bundle] === audio { self.sounds[bundle] = nil }
                }
            }
        }
    }

    /// A picture of a window, off the main thread: encode it, and say its size first when that changed.
    private func frame(_ s: Shared, _ pixels: CVPixelBuffer, _ micros: UInt64) {
        guard let link else { return }
        s.lock.lock()
        defer { s.lock.unlock() }
        guard !s.paused, !s.away else { return }
        s.lastPixels = pixels
        let w = CVPixelBufferGetWidth(pixels), h = CVPixelBufferGetHeight(pixels)
        // **Which part of this picture is the window**, said when it changes and with every new
        // stream: with something hung beside the window the picture is of both (`MacCapture`),
        // and the session keeps the window what it is and shows the rest past its edge
        // (`HostMessage::Part`). Before the picture it begins with, and before the `Stream` a
        // new size brings, so the first picture of that size is known for what it is.
        let part = s.capture.part
        let anew = s.encoder == nil || s.encoder?.width != w || s.encoder?.height != h
        if let part, anew || part != s.partSaid {
            s.partSaid = part
            let four = { (r: CGRect) in [Int(r.minX), Int(r.minY), Int(r.width), Int(r.height)] }
            link.say(["Part": ["window": Int(s.id), "from": Int(micros), "source": four(part.source),
                               "across": [Int(part.across.width), Int(part.across.height)],
                               "inside": four(part.inside), "beside": part.beside.map(four)]])
        }
        if anew {
            s.encoder?.invalidate()
            let id = s.id
            s.encoder = HostEncoder(width: w, height: h, kbit: s.kbit, fps: rateNow) { data, key, us in
                link.video(window: id, keyframe: key, capturedMicros: us, data)
            }
            if s.encoder == nil { print("host: the encoder would not start at \(w)x\(h)") }
            // Its size is known now, and with it its share of the limit.
            DispatchQueue.main.async { [weak self] in self?.rebudget() }
            s.wantsKey = true
            link.say(["Stream": ["window": Int(id), "codec": "H265", "width": w, "height": h, "eyes": "mono"]])
            // Its pixels are the Retina screen's: the session sizes it by its points.
            let points = s.capture.pointsPerPixel()
            if points > 0 { link.say(["Density": ["window": Int(id), "pixels_per_point": 1 / points]]) }
        }
        s.encoder?.encode(pixels, microseconds: micros, key: s.wantsKey)
        s.wantsKey = false
    }

    /// **The limit is shared by what each window is, now**: by its size in pixels, the one the
    /// session's keys are in counting three times over, nobody below 1.5 Mbit/s -- the Linux
    /// host's own sum, asked of the code they share (`sp_host_shares`,
    /// crates/spatiand-stream/src/budget.rs). It was the limit over the number of windows, fixed
    /// when a window's encoder was made: a screen shown beside a small window was held to half,
    /// and stayed there after the small one closed. Looked at every second, and when the limit,
    /// the focus or a window's size changes; a share that has moved by less than a quarter is
    /// left as it is. Off the main thread, which must never wait for a window's lock.
    private func rebudget(always: Bool = false) {
        let windows = shared.values.sorted { $0.id < $1.id }
        guard !windows.isEmpty else { return }
        let ceiling = UInt32(max(1_000, kbit))
        let focused = Int32(windows.firstIndex { $0.id == focus } ?? -1)
        budgetQueue.async {
            // By the size of the pictures it sends; before the first, by its window's.
            let sizes: [(UInt32, UInt32)] = windows.map { s in
                s.lock.lock()
                defer { s.lock.unlock() }
                if let encoder = s.encoder { return (UInt32(encoder.width), UInt32(encoder.height)) }
                return (UInt32(max(1, s.info.frame.width * s.capture.scale)), UInt32(max(1, s.info.frame.height * s.capture.scale)))
            }
            let widths = sizes.map(\.0), heights = sizes.map(\.1)
            var shares = [UInt32](repeating: 0, count: windows.count)
            sp_host_shares(ceiling, widths, heights, windows.count, focused, &shares)
            for (s, share) in zip(windows, shares) where share > 0 {
                s.lock.lock()
                if always || sp_host_share_worth_changing(UInt32(s.kbit), share) != 0 {
                    if s.kbit != Int(share) { print("host: window \(s.id) (\(s.info.app)) may use \(share) kbit/s of \(ceiling)") }
                    s.kbit = Int(share)
                    s.encoder?.setBitrate(Int(share))
                }
                s.lock.unlock()
            }
        }
    }
    private let budgetQueue = DispatchQueue(label: "host-budget", qos: .utility)

    /// The limit changed, here in the settings or by the device's word: every window's encoder
    /// is told its share of the new one.
    func bandwidthChanged() { rebudget(always: true) }

    /// The most pictures a second changed, in the settings or by what the device's display is:
    /// every window is captured, and its encoder paced, at the new rate.
    func rateChanged() {
        let now = rate
        guard now != rateNow || shared.values.contains(where: { $0.capture.rate != now }) else { return }
        if now != rateNow { print("host: windows are sent at up to \(now) pictures a second") }
        rateNow = now
        for s in shared.values {
            s.capture.setRate(now)
            budgetQueue.async { s.lock.lock(); s.encoder?.setRate(now); s.lock.unlock() }
        }
    }

    /// A window that is not changing sends nothing; so when a session asks for a picture, encode the last one again.
    /// Not on the main thread, which must never wait for a window's lock: the lock is held while the window's
    /// pictures are encoded, and an encoder that stops answering held it for good (see `HostEncoder.invalidate`).
    private func resend(_ s: Shared) {
        DispatchQueue.global(qos: .userInitiated).async {
            s.lock.lock()
            defer { s.lock.unlock() }
            s.wantsKey = true
            if !s.paused, let pixels = s.lastPixels, let encoder = s.encoder {
                encoder.encode(pixels, microseconds: UInt64(ProcessInfo.processInfo.systemUptime * 1_000_000), key: true)
                s.wantsKey = false
            }
        }
    }

    /// **The windows the room has put away and shows nowhere** (`ClientMessage::Away`, the whole
    /// set): a window in it is not captured, and nothing of it is encoded or sent -- its capture is
    /// stopped, its encoder given nothing; the moment it leaves the set it is captured anew and
    /// its last picture sent at once as a key frame, until the new capture's first comes. Its
    /// sound goes on (it is its application's, not its window's). Said only to a host that says
    /// it reads it, in its `Welcome`; a session that detaches takes its set with it (`detach`).
    private func away(_ now: Set<UInt16>) {
        for (id, s) in shared {
            s.lock.lock()
            let was = s.away
            s.away = now.contains(id)
            s.lock.unlock()
            guard s.away != was else { continue }
            if s.away {
                print("host: window \(id) (\(s.info.app)) is away in the room: not captured until it is back")
                s.capture.invalidate()
            } else {
                print("host: window \(id) (\(s.info.app)) is shown again: captured anew, its last picture sent at once")
                s.capture = MacCapture(s.info)
                capture(s)
                resend(s)
            }
        }
    }

    // MARK: what the session says

    private func windowNumber(_ fields: [String: Any]) -> UInt16? {
        (fields["window"] as? NSNumber).map { UInt16(truncatingIfNeeded: $0.intValue) }
    }

    /// Whether the session attached now keeps Spatiand's applications' settings.
    private var settingsPeer = false

    private func settingsReplies(_ text: UnsafeMutablePointer<CChar>?) -> [Any] {
        guard let text else { return [] }
        defer { sp_settings_free(text) }
        let json = String(cString: text)
        return ((try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [Any]) ?? []
    }

    private func sayAll(_ replies: [Any]) {
        for reply in replies { link?.say(["ConfigSync": reply]) }
    }

    private func said(_ message: [String: Any]) {
        guard let (name, body) = message.first else { return }
        let fields = body as? [String: Any] ?? [:]
        if ProcessInfo.processInfo.environment["SPATIAND_DEBUG"] != nil, name != "InputAt" { print("host: session said \(name) \(fields)") }
        // **A locked Mac is used from nowhere**: no key, pointer, menu, launch, close, resize or
        // bringing forward from the session, only told that it waits (`Held`) -- as no one at
        // its own keyboard could do any of that before unlocking it.
        if macLocked, ["Input", "InputAt", "Menu", "Launch", "Close", "Configure", "Focus", "NoticePress", "ForceQuit", "Pad"].contains(name) {
            if name == "Menu" { link?.say(["Menu": "Done"]) }
            // (A pad says its whole state many times a second: it is only left at rest.)
            if name == "Pad" { HostPad.shared.rest(); return }
            if !name.hasPrefix("Input") || !toldLocked { sayHeld() }
            return
        }
        // (Not by pointing alone: where the pointer is, is said every frame, moved or not.)
        if !macLocked, ["Launch", "Show", "Close", "Menu", "Button", "Key", "Text", "Scroll", "FingerScroll"].contains((fields["input"] as? [String: Any])?.first?.key ?? name),
           screensSleep { wokenByTheSession() }
        switch name {
        case "Hello":
            // **Its display's rate is the rate here**, up to the owner's limit, as on a Linux
            // host: the device's glasses show 72 pictures a second, and were sent sixty.
            if let mhz = (fields["refresh_mhz"] as? NSNumber)?.intValue, (24_000...240_000).contains(mhz), mhz != sessionRefreshMhz {
                sessionRefreshMhz = mhz
                print("host: the session's display runs at \(Double(mhz) / 1000) Hz")
            }
            rateChanged()
        case "Pad":
            // The buddy's controller, whole: written into this Mac's own (`HostPad`).
            HostPad.shared.apply(fields)
        case "ForceQuit":
            // The application outright, when asking it to close has not worked: on a Linux host
            // every process it started, here what macOS's own Force Quit does to it.
            if let app = fields["app"] as? String { forceQuit(app) }
        case "Detach":
            // Goodbye: the applications stay. The link closes next, and `detach` does the rest;
            // what the session was holding is let go of now.
            print("host: the session said goodbye")
            releaseEverything()
            HostPad.shared.rest()
        case "ConfigSync":
            // Spatiand's applications' settings: handed to the shared logic, and its answers
            // said back. From now on, what changes here is said too (see `tick`).
            if !settingsPeer { sp_settings_linked(UInt32(SP_SETTINGS_FROM_A_SESSION)) }
            settingsPeer = true
            if let data = try? JSONSerialization.data(withJSONObject: body, options: [.fragmentsAllowed]), let text = String(data: data, encoding: .utf8) {
                sayAll(settingsReplies(sp_settings_said_on(UInt32(SP_SETTINGS_FROM_A_SESSION), text)))
            }
        case "Launch":
            if let app = fields["app"] as? String { launch(app) }
        case "Show":
            // (Locked, it is remembered and shown when this Mac is unlocked: the session is
            // waiting for it, and says so.)
            if let id = windowNumber(fields), let info = offered[id] {
                askedFor.insert(info.windowID)
                reconcile()
            }
            if macLocked { sayHeld() }
        case "NoticePress":
            // The card a banner of this Mac's is on was pressed in the session's room: the
            // banner is pressed, which opens what it came from, and that application's windows
            // are shown to the session (`Notices.onOpened`).
            print("host: the session pressed a notification's card")
            // Forgotten if the press opened nothing, and after 2 s whatever happened: a press of
            // the room's own card later is not taken for the session's.
            let press = UUID()
            pressedNotice = press
            Notices.shared.pressed { [weak self] opened in
                if !opened, self?.pressedNotice == press { self?.pressedNotice = nil }
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [weak self] in
                if self?.pressedNotice == press { self?.pressedNotice = nil }
            }
        case "Close":
            if let id = windowNumber(fields), let s = shared[id] {
                // A screen is not closed, only no longer shown: and then on offer again.
                if s.info.display != nil { askedFor.remove(s.info.windowID); reconcile() } else { close(s.info) }
            }
        case "Configure":
            if let id = windowNumber(fields), let s = shared[id], let w = (fields["width"] as? NSNumber)?.doubleValue,
               let h = (fields["height"] as? NSNumber)?.doubleValue {
                resize(s, pixelsWide: w, high: h)
            }
        case "Focus":
            focus = windowNumber(fields)
            stopRepeating()
            // **Nothing is down after it but what the device says is**, which is said anew with it of a Shift that is
            // held still; as on a Linux host (its `input::focus`). What was let go of elsewhere meanwhile nobody may
            // ever say.
            for key in hands.letGoOfKeys() { MacInput.key(code: key.mac, flags: [], down: false, pid: key.pid) }
            // The one being used counts for more of the limit.
            rebudget()
            if let id = focus, let s = shared[id] {
                if onSharedScreen(s.info) {
                    print("host: \(s.info.app) has the session's keys; it is on a screen the session is shown, so the Mac's front window is left as it is until it is pressed")
                } else {
                    let info = s.info
                    NSRunningApplication(processIdentifier: info.pid)?.activate()
                    // **And that window of it**, as in the room (`RoomWindows.raise`): the keys go to the
                    // application, which gives them to whichever of its windows is in front -- with two of
                    // them shown, what was typed into one arrived in the other. Not when it is in front
                    // already, which would close a list it has open.
                    MacInput.real.async {
                        guard info.display == nil, MacWindows.frontWindow() != info.windowID, let window = MacWindows.axWindow(info) else { return }
                        AXUIElementPerformAction(window, kAXRaiseAction as CFString)
                        AXUIElementSetAttributeValue(window, kAXMainAttribute as CFString, kCFBooleanTrue)
                    }
                }
            }
        case "WantKeyframe":
            if let id = windowNumber(fields), let s = shared[id] { resend(s) }
        case "Away":
            away(Set(((fields["windows"] as? [NSNumber]) ?? []).map { UInt16(truncatingIfNeeded: $0.intValue) }))
        case "InputAt", "Input":
            if let id = windowNumber(fields), let input = fields["input"] {
                // (An older session says no time of its own: then it is when it came.)
                let ms = (fields["time_ms"] as? NSNumber)?.uint32Value ?? UInt32(truncatingIfNeeded: Int(ProcessInfo.processInfo.systemUptime * 1000))
                if let s = shared[id] { act(on: s, input, at: ms) } else { released(input) }
            }
        case "Clipboard":
            clipboard.fromHost(fields)
        case "Menu":
            menu(body)
        case "Bandwidth":
            if let k = (fields["max_kbit"] as? NSNumber)?.intValue {
                askedKbit = min(max(k, 2_000), 40_000)
                bandwidthChanged()
            }
        default:
            // What a session can say that a Mac has nothing to do with, the same as or beyond a
            // Linux host: `Visibility` (no host acts on it yet, and no session says it),
            // `Viewport` (a head, for an application that draws the room: a Mac's windows are
            // its desktop's, none is a world; it comes as a datagram and is dropped in the
            // transport) and `Glasses` (whether such an application should be the world).
            break
        }
    }

    /// Every instance of the application ends at once, unsaved work with it (never Spatiand).
    private func forceQuit(_ bundle: String) {
        let apps = NSRunningApplication.runningApplications(withBundleIdentifier: bundle).filter { $0 != .current }
        guard !apps.isEmpty else { print("host: asked to force-quit \(bundle), which is not running"); return }
        print("host: the session force-quit \(bundle)")
        for app in apps { app.forceTerminate() }
        launched.remove(bundle)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { [weak self] in self?.reconcile() }
    }

    // MARK: an application's menus

    /// The menus of the session's windows' applications, read and pressed as in the room
    /// (`RoomMenus`), each level said over the link. On a queue of their own: an application
    /// answers Accessibility when it likes.
    private let menuQueue = DispatchQueue(label: "host-menus")
    private lazy var menus = RoomMenus(say: { [weak self] title, rows, level in
        self?.link?.say(["Menu": ["Level": ["title": title, "rows": rows.map { ["label": $0.label, "detail": $0.detail] }, "level": Int(level)]]])
    }, done: { [weak self] in
        self?.link?.say(["Menu": "Done"])
    })

    /// What the session said of a window's menus: open them (`{"Open": {"window": n}}`), choose a
    /// row (`{"Choose": {"row": n}}`) or go back up (`"Back"`).
    private func menu(_ body: Any) {
        let menus = self.menus
        if let ask = body as? [String: Any], let (name, value) = ask.first {
            let fields = value as? [String: Any] ?? [:]
            switch name {
            case "Open":
                guard let id = windowNumber(fields), let s = shared[id], s.info.display == nil else {
                    link?.say(["Menu": "Done"])
                    return
                }
                let info = s.info
                print("host: the session opened the menus of \(info.app)")
                // What is chosen is done to this window, not to whichever of the app's is in
                // front: it is brought forward, as the room does with its own (`RoomWindows.menu`).
                NSRunningApplication(processIdentifier: info.pid)?.activate()
                menuQueue.async {
                    if let window = MacWindows.axWindow(info) { AXUIElementPerformAction(window, kAXRaiseAction as CFString) }
                    menus.onChosen = { [weak self] in DispatchQueue.main.async { self?.reconcile() } }
                    menus.open(pid: info.pid, name: info.app)
                }
            case "Choose":
                let row = (fields["row"] as? NSNumber)?.intValue ?? -1
                // (None from an older session: taken as before.)
                let level = (fields["level"] as? NSNumber).map { UInt32(truncatingIfNeeded: $0.intValue) }
                menuQueue.async { menus.choose(row, in: level); PasteboardEvents.poke() }
            default:
                break
            }
        } else if body as? String == "Back" {
            menuQueue.async { menus.back() }
        }
    }

    // MARK: launching, closing, resizing

    private func launch(_ bundle: String) {
        // Nothing named: the session only asked to use this computer.
        guard !bundle.isEmpty else { if macLocked { sayHeld() }; return }
        launched.insert(bundle)
        if macLocked { sayHeld() }
        // **Also one that runs already**, as the Mac's own room opens one (`Room.launch`): macOS then has it
        // open a window where it has none, or show the ones it has hidden. Finder always runs, and Safari
        // or Mail goes on with its last window closed: pressed on the device, nothing of them ever came.
        // (The copy that runs, where it is not the one macOS would start.)
        let runs = NSRunningApplication.runningApplications(withBundleIdentifier: bundle).first?.bundleURL
        if bundle == Bundle.main.bundleIdentifier {
            openSettings?()
        } else if let url = runs ?? NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundle) {
            NSWorkspace.shared.openApplication(at: url, configuration: NSWorkspace.OpenConfiguration())
        }
        reconcile()
    }

    // MARK: links (`MacLinks`)

    /// One of these applications, the nearest to who asked first, wants a link opened: whether a device has it in
    /// use, and whether the link has gone there.
    func linkAsked(_ url: String, by bundles: [String]) -> (used: Bool, sent: Bool) {
        guard attached, let link, !bundles.isEmpty else { return (false, false) }
        let windows = Set(shared.values.filter { $0.info.display == nil }.map(\.info.bundle))
        // Whose windows are on a screen the device is shown.
        let displays = sharedScreens()
        let pids: Set<pid_t> = displays.isEmpty ? [] : Set(MacWindows.onScreen().filter { $0.layer == 0 && Self.isOn(displays, $0.frame) }.map(\.pid))
        let onScreen = Set(pids.compactMap { NSRunningApplication(processIdentifier: $0)?.bundleIdentifier })
        guard let asker = MacLinks.inUse(bundles, windows: windows, onScreen: onScreen, launched: launched) else { return (false, false) }
        return (true, link.openLink(url, app: asker.app, asker: asker.asker))
    }

    /// The device is shown an application's windows, as one it had started: the browser that has just opened a
    /// link for it (`Notices.onOpened` does the same of what a notification opens).
    func showWindows(of bundle: String) {
        guard attached else { return }
        launched.insert(bundle)
        reconcile()
    }

    /// A word of this Mac's to whoever uses the device.
    func tell(_ words: String) {
        link?.say(["Notice": ["text": "\(Host.current().localizedName ?? "This Mac")\n" + words.replacingOccurrences(of: "\n", with: ". ")]])
    }

    /// The windows being asked to close, on the main thread.
    private var closing: Set<CGWindowID> = []

    /// The window's own close button, pressed. **Off the main thread, and not where the pointer and
    /// the keys are posted**: a program that asks "Save?" in a dialog of its own answers the press
    /// only when that is over, or macOS gives up on it, seconds later, and nothing could be pointed
    /// at or typed meanwhile -- the answer to that question among it. Asked once until then.
    private func close(_ info: MacWindowInfo) {
        guard closing.insert(info.windowID).inserted else { return }
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            var button: CFTypeRef?
            if let window = MacWindows.axWindow(info),
               AXUIElementCopyAttributeValue(window, kAXCloseButtonAttribute as CFString, &button) == .success, let button {
                AXUIElementPerformAction(button as! AXUIElement, kAXPressAction as CFString)
            }
            DispatchQueue.main.async { self?.closing.remove(info.windowID) }
        }
    }

    /// Once the viewer's drag has stopped; see `SettledResize`.
    private let sizes = SettledResize()

    private func resize(_ s: Shared, pixelsWide: Double, high: Double) {
        // (A question of macOS's is as large as macOS makes it, and it refuses the try; Spatiand's
        // settings have one size.)
        guard !s.info.prompt, s.info.pid != Self.me else { return }
        let scale = s.capture.scale
        let info = s.info
        sizes.want(UInt32(truncatingIfNeeded: info.windowID)) {
            // (Given as near as fits its screen below the menu bar and clear of the Dock.)
            MacWindows.keepWithinReach(info, wanted: CGSize(width: pixelsWide / scale, height: high / scale))
        }
    }

    // MARK: input

    private static let terminals: Set<String> = ["com.apple.Terminal", "com.googlecode.iterm2", "net.kovidgoyal.kitty", "org.alacritty",
                                                 "com.mitchellh.ghostty", "com.github.wez.wezterm", "dev.warp.Warp-Stable"]

    private var controlIsCommand: Bool { Defaults.store.object(forKey: "hostControlIsCommand") as? Bool ?? true }

    private func flags(for app: String) -> CGEventFlags {
        var flags: CGEventFlags = []
        if hands.has(42) || hands.has(54) { flags.insert(.maskShift) }
        if hands.has(56) || hands.has(100) { flags.insert(.maskAlternate) }
        if hands.has(29) || hands.has(97) {
            // A Mac user's copy and paste are Command; on the device they are Control. A terminal
            // keeps Control, which is an interrupt there.
            flags.insert(controlIsCommand && !Self.terminals.contains(app) ? .maskCommand : .maskControl)
        }
        if hands.has(125) || hands.has(126) { flags.insert(.maskCommand) }
        if capsLock { flags.insert(.maskAlphaShift) }
        return flags
    }

    private static let macKey: [UInt32: UInt16] = {
        var table: [UInt32: UInt16] = [:]
        for (mac, evdev) in KeyMap.evdev where table[evdev] == nil { table[evdev] = mac }
        return table
    }()

    /// **What is let go of is let go of, whatever window it was for**, as on a Linux host: the key or
    /// the button may have closed its window. The release of one that is not shown was dropped, and
    /// Control, held as Control-W closed a Finder window, was held here from then on: every key typed
    /// into another was a Command shortcut, Command-Q among them.
    private func released(_ input: Any) {
        guard let (kind, body) = (input as? [String: Any])?.first, let fields = body as? [String: Any],
              let pressed = fields["pressed"] as? Bool, !pressed else { return }
        if kind == "Key", let code = (fields["code"] as? NSNumber)?.uint32Value {
            if repeating?.key == code { stopRepeating() }
            if let key = hands.released(key: code) { MacInput.key(code: key.mac, flags: [], down: false, pid: key.pid) }
        } else if kind == "Button", let code = (fields["button"] as? NSNumber)?.intValue {
            if hands.released(button: code) { letGo(ofButton: code) }
        }
    }

    /// `ms`: when it was done, by the device's clock.
    private func act(on s: Shared, _ input: Any, at ms: UInt32) {
        let info = s.info
        // A message with no fields is its bare name.
        if let name = input as? String {
            if name == "ScrollStop" { MacInput.real.async { MacInput.pad.stopped() } }
            if name == "Leave" { pointerLeaves(s) }
            return
        }
        guard let (kind, body) = (input as? [String: Any])?.first, let fields = body as? [String: Any] else { return }
        switch kind {
        case "Motion":
            guard let x = (fields["x"] as? NSNumber)?.doubleValue, let y = (fields["y"] as? NSNumber)?.doubleValue else { return }
            let dragged: CGEventType = pressedButton == .right ? .rightMouseDragged : (pressedButton == .center ? .otherMouseDragged : .leftMouseDragged)
            let type: CGEventType = pressedDown ? dragged : .mouseMoved
            let point = s.capture.screenPoint(x: x, y: y)
            let (down, button) = (pressedDown, pressedButton)
            let modifiers: CGEventFlags = down ? flags(for: info.bundle) : []
            // The session says where the pointer is every frame, moved or not. Said again it is
            // nothing: on a screen it would pull the Mac's own pointer back, over and over,
            // from whoever is moving it there.
            let same = lastPoint == (x, y) && !pointerLeft
            lastPoint = (x, y)
            pointerLeft = false
            if same { return }
            // Carried with the button down, it is the real pointer that is carried; only
            // pointed, the application is told and the real pointer is left where it is.
            MacInput.moved {
                // In a screen the pointer is the Mac's real one, pressed or not.
                if down || info.display != nil { MacInput.realMouse(type, button: button, at: point, clicks: 1, flags: modifiers) }
                else { MacInput.mouse(type, button: button, at: point, clicks: 1, window: info.windowID, pid: info.pid) }
            }
        case "Button":
            guard let code = (fields["button"] as? NSNumber)?.intValue, let down = fields["pressed"] as? Bool else { return }
            let button = Self.mouseButton(code)
            let point = s.capture.screenPoint(x: lastPoint.0, y: lastPoint.1)
            var clicks = 1
            if down {
                if let last = lastClick {
                    clicks = Int(sp_host_clicks(UInt32(last.count), last.ms, ms, Double(point.x - last.point.x), Double(point.y - last.point.y)))
                }
                lastClick = (ms, point, clicks)
                pressedButton = button
                hands.pressed(button: code, in: s.id)
            } else {
                clicks = lastClick?.count ?? 1
                _ = hands.released(button: code)
                // (Another still down: what moves now is a drag of that one.)
                if let still = hands.buttons.keys.first { pressedButton = Self.mouseButton(still) }
            }
            // Shift, Control and the rest as the session has them down: a Shift-click is one here too.
            let modifiers = flags(for: info.bundle)
            let type: CGEventType = {
                switch button {
                case .right: return down ? .rightMouseDown : .rightMouseUp
                case .center: return down ? .otherMouseDown : .otherMouseUp
                default: return down ? .leftMouseDown : .leftMouseUp
                }
            }()
            let others = Set(shared.values.map(\.info.windowID)).union(offered.values.map(\.windowID))
            let move = MacInput.takeMove()
            MacInput.real.async {
                move?()
                if down, info.display == nil { MacInput.bringForward(info, at: point, others: others) }
                MacInput.realMouse(type, button: button, at: point, clicks: clicks, flags: modifiers)
            }
            // A click may have been a menu's Copy.
            if !down { PasteboardEvents.poke(); lookBeside(info) }
        case "Scroll":
            let h = (fields["horizontal"] as? NSNumber)?.doubleValue ?? 0
            let v = (fields["vertical"] as? NSNumber)?.doubleValue ?? 0
            // A notch is a few units and a trackpad's pixels are many; a notch is about forty pixels.
            func pixels(_ d: Double) -> Int32 { Int32(-d * (abs(d) <= 3 ? 40 : 1)) }
            let point = s.capture.screenPoint(x: lastPoint.0, y: lastPoint.1)
            let others = Set(shared.values.map(\.info.windowID)).union(offered.values.map(\.windowID))
            let again = Date().timeIntervalSince(scrolledAt) > 0.5
            scrolledAt = Date()
            MacInput.real.async {
                // Scrolled where the real pointer is, so the window has to be what is under it.
                if again, info.display == nil { MacInput.bringForward(info, at: point, others: others) }
                MacInput.realScroll(dx: pixels(h), dy: pixels(v), at: point)
            }
        case "FingerScroll":
            // A pad's, exact. Taken as points, not the picture's pixels: the room's swipe is
            // measured for a window's points (it says the window's density, `Density`), and in
            // pixels a Retina window scrolled half as far as any other for the same swipe.
            let h = -((fields["horizontal"] as? NSNumber)?.doubleValue ?? 0)
            let v = -((fields["vertical"] as? NSNumber)?.doubleValue ?? 0)
            let point = s.capture.screenPoint(x: lastPoint.0, y: lastPoint.1)
            let others = Set(shared.values.map(\.info.windowID)).union(offered.values.map(\.windowID))
            let again = Date().timeIntervalSince(scrolledAt) > 0.5
            scrolledAt = Date()
            MacInput.pad.heard(dx: h, dy: v)
            MacInput.real.async {
                if again, info.display == nil { MacInput.bringForward(info, at: point, others: others) }
                MacInput.pad.moved(at: point, window: info.windowID)
            }
        case "Text":
            // A character the session's keyboard has no key for (an emoji from its on-screen
            // keyboard): typed as Unicode, as SpatiKey's typing is, into what has the Mac's keys
            // -- which the session's focus has made this window.
            guard let character = fields["character"] as? String, !character.isEmpty,
                  let source = CGEventSource(stateID: .hidSystemState) else { return }
            MacInput.real.async { SpatiKeyTyping.post(text: character, source: source) }
        case "Key":
            guard let code = (fields["code"] as? NSNumber)?.uint32Value, let down = fields["pressed"] as? Bool else { return }
            // Caps Lock turns over as it goes down, and rides on the keys that follow as Shift does.
            if code == 58, down, !hands.has(code) { capsLock.toggle() }
            if down { hands.pressed(key: code, in: s.id) } else { _ = hands.released(key: code) }
            // (Its own release ends a key's repeating, and another key that goes down takes it over, in
            // `startRepeating`. Not a modifier: Shift pressed while an arrow is held goes on, selecting,
            // as with this Mac's own keyboard.)
            if !down, repeating?.key == code { stopRepeating() }
            // The modifiers ride on the keys that follow; they are not keys of their own here.
            if [42, 54, 29, 97, 56, 100, 125, 126, 58].contains(code) { return }
            // (As macOS calls the key on this Mac's keyboard: an ISO one has two the other way about.)
            guard let mac = Self.macKey[code].map(KeyMap.place) else { return }
            // A screen's keys go to whatever has the keys on the Mac, as a keyboard's do.
            let pid: pid_t? = info.display != nil ? nil : info.pid
            if down {
                hands.posted(key: code, as: .init(mac: mac, pid: pid))
                startRepeating(code, mac: mac, pid: pid, in: s)
                lookBeside(info)
            }
            MacInput.key(code: mac, flags: NSEvent.ModifierFlags(rawValue: UInt(flags(for: info.bundle).rawValue)), down: down, pid: pid)
            // A key let go of with a modifier held may have copied.
            if !down, hands.has(29) || hands.has(97) || hands.has(125) || hands.has(126) { PasteboardEvents.poke() }
        default:
            break
        }
    }

    /// **A key held on the device repeats here**, as its own keyboard's does: macOS repeats the keys of
    /// a keyboard and not one that is posted, so Backspace held took one letter away. (A Linux host's
    /// applications repeat by themselves; it tells them how fast.) After this Mac's own delay and at
    /// its own rate, each marked as a repeat, with the modifiers held then.
    ///
    /// **This timer is there while such a key is down and at no other time**: made as the key goes
    /// down, and gone as it comes up, another goes down, its window or the session's keys go
    /// elsewhere, the session leaves or this Mac is locked. On the main thread.
    ///
    /// **And it ends when nothing has come from the device for a second and a half** (`HostLink.heard`): out
    /// of reach, its letting go of the key cannot arrive, and its link is given up only after fifteen
    /// seconds, in which a Backspace that was held went on taking letters away.
    private var repeating: (key: UInt32, window: UInt16, timer: DispatchSourceTimer)?

    private func startRepeating(_ key: UInt32, mac: UInt16, pid: pid_t?, in s: Shared) {
        stopRepeating()
        let bundle = s.info.bundle
        var heard = link?.heard() ?? 0, heardAt = Date()
        let timer = DispatchSource.makeTimerSource(queue: DispatchQueue.main)
        timer.schedule(deadline: .now() + NSEvent.keyRepeatDelay, repeating: max(NSEvent.keyRepeatInterval, 0.01))
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            let now = self.link?.heard() ?? 0
            if now != heard {
                (heard, heardAt) = (now, Date())
            } else if Date().timeIntervalSince(heardAt) > 1.5 {
                print("host: nothing comes from the device; the key it held no longer repeats")
                self.stopRepeating()
                return
            }
            MacInput.key(code: mac, flags: NSEvent.ModifierFlags(rawValue: UInt(self.flags(for: bundle).rawValue)), down: true, pid: pid, isRepeat: true)
        }
        repeating = (key, s.id, timer)
        timer.resume()
    }

    private func stopRepeating() {
        repeating?.timer.cancel()
        repeating = nil
    }

    /// **The device's pointer has left this window**, and its program is told as it was told of the
    /// pointer on it: by a movement of its own, to just outside the window and what hangs beside it.
    /// Nothing was said, and what had lit up or unfolded under the pointer stayed so. Not with a
    /// button down, whose drag may go anywhere; and a screen's pointer is the Mac's real one, which
    /// stays where it is.
    private func pointerLeaves(_ s: Shared) {
        let info = s.info
        guard !pressedDown, info.display == nil else { return }
        pointerLeft = true
        let frame = s.capture.frame()
        let outside = CGPoint(x: frame.minX - 4, y: frame.minY - 4)
        // (After the last movement on it, and not in place of it: the next may be another window's.)
        let move = MacInput.takeMove()
        MacInput.real.async {
            move?()
            MacInput.mouse(.mouseMoved, button: .left, at: outside, clicks: 1, window: info.windowID, pid: info.pid)
        }
    }
    /// The pointer has left the window it was in: a movement to the same place again is one.
    private var pointerLeft = false
    /// Whether the session's Caps Lock is on: its keyboard's here, as a Linux host's keyboard has it,
    /// for as long as this Mac is a host.
    private var capsLock = false

    private var pressedDown: Bool { !hands.buttons.isEmpty }
    private var scrolledAt = Date.distantPast
    private var lastPoint: (Double, Double) = (0, 0)
}
