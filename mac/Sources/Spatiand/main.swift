//  main.swift — Spatiand's menu-bar app.
//
//  The whole interface until something is open is one icon at the top right of the screen. Its
//  menu says what Spatiand is doing, where its windows go, and where its sound plays. Everything
//  else -- the computers it is paired with, the windows it is showing -- will appear in it as the
//  parts that make them are written; today those sections say so.
//
//  `Spatiand --selftest` prints what it can see and exits, for checking without a screen.

import AppKit
import AVFoundation
import CSpatiand

setvbuf(stdout, nil, _IOLBF, 0)

// --pasteboard-text <name>: the text on the pasteboard of that name, as a program that pastes is given
// it: `--selftest-local`'s, which has one of its own. (Before the log is opened: it is read from here.)
if let at = CommandLine.arguments.firstIndex(of: "--pasteboard-text"), CommandLine.arguments.count > at + 1 {
    let text = NSPasteboard(name: .init(CommandLine.arguments[at + 1])).string(forType: .string) ?? ""
    FileHandle.standardOutput.write(Data(text.utf8))
    exit(0)
}

// The measured head the app carries, if it does: told to the audio code by the environment, which is
// all it reads. A copy run from the build folder has none and uses the parametric head.
if let frameworks = Bundle.main.privateFrameworksPath, let resources = Bundle.main.resourcePath,
   FileManager.default.fileExists(atPath: frameworks + "/libmysofa.1.dylib"),
   FileManager.default.fileExists(atPath: resources + "/default.sofa") {
    setenv("SPATIAND_MYSOFA_LIBRARY", frameworks + "/libmysofa.1.dylib", 0)
    setenv("SPATIAND_HRTF_DATASET", resources + "/default.sofa", 0)
}

// Run from its bundle, Spatiand has no terminal, so what it says goes to a log, kept to a size that
// does not matter: ~/Library/Logs/Spatiand/spatiand.log. Run from a shell it still says it there.
if Bundle.main.bundleURL.pathExtension == "app", isatty(STDOUT_FILENO) == 0 {
    let dir = NSString("~/Library/Logs/Spatiand").expandingTildeInPath
    try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
    let path = dir + "/spatiand.log"
    if let size = (try? FileManager.default.attributesOfItem(atPath: path))?[.size] as? Int, size > 2_000_000 {
        try? FileManager.default.removeItem(atPath: path + ".old")
        try? FileManager.default.moveItem(atPath: path, toPath: path + ".old")
    }
    var info = stat()
    // Only when stdout is nowhere useful: `open --stdout` or a shell redirect is left alone.
    if fstat(STDOUT_FILENO, &info) == 0, (info.st_mode & S_IFMT) != S_IFREG {
        freopen(path, "a", stdout)
        freopen(path, "a", stderr)
        setvbuf(stdout, nil, _IOLBF, 0)
        print("--- Spatiand started \(Date())")
    }
}

final class App: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
    private let glasses = GlassesWatcher()
    private let pairing = PairingUI()
    private let hotkeys = Hotkeys()
    private lazy var settings = SettingsWindow(hotkeyStatus: { [unowned self] in
        let menu = hotkeys.status[.menu] == true
        let tab = hotkeys.status[.settings] == true
        if menu && tab { return "Both chords are active." }
        var problems: [String] = []
        if !menu { problems.append("Ctrl-Space is taken by macOS (Keyboard \u{2192} Keyboard Shortcuts \u{2192} Input Sources)") }
        if !tab { problems.append("Ctrl-Tab could not be registered") }
        return problems.joined(separator: "; ") + "."
    }, hotkeysChanged: { [unowned self] in
        if Settings.hotkeys { hotkeys.enable() } else { hotkeys.disable() }
    })

    private var signalSources: [DispatchSourceSignal] = []

    /// The glasses go back to their ordinary mode, the Mac gets its mouse back, and a device using
    /// this Mac as its host is told it stops, however the app is ended: from the menu (Quit,
    /// Restart), by `kill` (an install), with Ctrl-C, or by the Mac logging out or shutting down
    /// (which come here as a Quit).
    func applicationWillTerminate(_ note: Notification) { giveEverythingBack() }

    private func giveEverythingBack() {
        // (No link starts the room again from here on.)
        MacLinks.shared.end()
        // **The device first** (`MacHost.stop`; once: a second time, the host is not running): told
        // while all here is still up, it lets go of this Mac's windows at once and says the host is
        // stopping -- a moment, a second at most where it does not answer. The room's going is this
        // Mac's own and takes longer (the glasses back to 2D, a recording finished); and should it
        // not come back, the device has not been left to wait out the link behind it.
        if MacHost.shared.running { MacHost.shared.stop() }
        Room.shared.stop()
        SystemGestures.swipesOff(false)
    }

    private func handleSignals() {
        // An application that dies while the room is writing to it (its sound, the microphone's
        // samples) is an error of that write, not the end of the room: on 2026-11-23 SpatiPal
        // was killed while it listened, and the room went with it without a word (launchd:
        // "exited due to SIGPIPE"). A Rust program ignores the signal from its start; this is a
        // Swift one with the Rust inside it.
        signal(SIGPIPE, SIG_IGN)
        for number in [SIGTERM, SIGINT, SIGHUP] {
            // Caught by something that does nothing, for the source below to answer, and **not ignored**: what
            // is ignored here is ignored by every program started from here, and `kill` did nothing to them.
            signal(number) { _ in }
            let source = DispatchSource.makeSignalSource(signal: number, queue: .main)
            source.setEventHandler { [weak self] in
                self?.giveEverythingBack()
                // A moment for the glasses to hear it before the cable's other end goes quiet.
                RunLoop.main.run(until: Date().addingTimeInterval(0.3))
                exit(0)
            }
            source.resume()
            signalSources.append(source)
        }
        // SIGUSR1 and SIGUSR2 are the room's, as on the Deck: a screenshot and a recording asked
        // for from outside (`kill -USR1 $(pgrep -x Spatiand)`), handled in Rust and left alone here.
        sp_catch_requests()
    }

    /// (Before the rest: a link that macOS started Spatiand for is handed over between the two.)
    func applicationWillFinishLaunching(_ note: Notification) { MacLinks.shared.listen() }

    func applicationDidFinishLaunching(_ note: Notification) {
        // One Spatiand at a time: a second would fight the first for the glasses and the host.
        guard OnlyOne.take() else {
            print("Spatiand is already running; this one stops")
            // (Not with a link of the owner's in its hands.)
            if MacLinks.shared.leave({ exit(0) }) { return }
            exit(0)
        }
        handleSignals()
        // Once, if banners are seen muted while the display is shared: see NotificationReminder.
        NotificationReminder.start()
        // Put back as they were if the last Spatiand ended with the room holding the trackpad.
        SystemGestures.swipesOff(false)
        if let button = item.button {
            button.image = NSImage(systemSymbolName: "eyeglasses", accessibilityDescription: "Spatiand")
        }
        // While dictation has the microphone the icon says so, whatever else is plugged in.
        MacDictation.shared.onListening = { [unowned self] _ in self.refreshIcon() }
        MacDictation.shared.begin()
        let menu = NSMenu()
        menu.delegate = self
        item.menu = menu
        glasses.onChange = { [weak self] _ in self?.refreshIcon() }
        glasses.start()
        refreshIcon()
        settings.onShown = { MacHost.shared.settingsWindow($0) }
        MacHost.shared.openSettings = { [weak self] in self?.settings.show() }
        // (Before a device can come, and also where this Mac is no host any more.)
        HostSpeakers.shared.start()
        HostMicrophone.shared.begin()
        MacHost.shared.useFile = NSString("~/Library/Application Support/Spatiand/host-in-use").expandingTildeInPath
        MacHost.shared.sayUse()
        if Settings.hostEnabled { MacHost.shared.start() }
        // SpatiKey's service, from launch and whether or not the room is up: the Touch ID panel has
        // to come from this app (docs/spatikey.md).
        SpatiKeyGuard.shared.start()
        pairing.start()
        // With the glasses on and the mouse and keyboard theirs, these are the room's own launcher
        // and settings: the Mac's menu is out of sight. Otherwise they are the Mac's.
        hotkeys.onMenu = { [weak self] in
            if Room.shared.inGlasses, RoomTap.shared.holding { Self.press(1) } else { self?.item.button?.performClick(nil) }
        }
        hotkeys.onSettings = { [weak self] in
            if Room.shared.inGlasses, RoomTap.shared.holding { Self.press(0) } else { self?.settings.show() }
        }
        if Settings.hotkeys { hotkeys.enable() }
        hotkeys.onWorlds = { if Room.shared.inGlasses, RoomTap.allowed(ask: false) { RoomTap.shared.toggle() } }
        hotkeys.enableWorlds()
        Model.shared.onProblem = { PairingUI.alert("Spatiand", $0) }
        Room.shared.onChange = { [weak self] in self?.refreshIcon() }
        // The display goes away for a moment whenever the glasses change mode -- which they do as
        // the room starts, going to two eyes -- and comes back: wait for it again. Unplugged for
        // good is the USB going, which `refreshIcon` hears.
        // Only while the room is in the glasses: gone from them, it waits for nothing, and is
        // given the screen when they are wanted again.
        Room.shared.screen.onLost = { if Room.shared.inGlasses { Room.shared.screen.start() } }
        // **Locked, the glasses are given back to macOS**, its lock screen on them. Its lock
        // screen is on the main screen, and where that is the virtual one (MacScreens.leadIfAlone)
        // nobody could see it: the glasses woke to the wallpaper, and nothing answered
        // (littleotter, 2026-11-09). Unlocked, the room comes back as it does at a plug-in.
        let distributed = DistributedNotificationCenter.default()
        distributed.addObserver(forName: .init("com.apple.screenIsLocked"), object: nil, queue: .main) { [weak self] _ in self?.locked(true) }
        distributed.addObserver(forName: .init("com.apple.screenIsUnlocked"), object: nil, queue: .main) { [weak self] _ in self?.locked(false) }
        // And whenever the screens wake while it is locked: asleep, the glasses are not there to
        // be arranged, and the lock screen came up on the virtual screen again.
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.screensDidWakeNotification, object: nil, queue: .main) { [weak self] _ in
            if self?.screenLocked == true { MacScreens.letGoForLock(); MacScreens.yieldToGlasses() }
        }
        // Started with the Mac already locked: as though it had just been.
        if (CGSessionCopyCurrentDictionary() as? [String: Any])?["CGSSessionScreenIsLocked"] as? Bool == true {
            screenLocked = true
            MacHost.shared.macLocked = true
            print("screens: started with the Mac locked; the glasses are its lock screen's until it is unlocked")
            DispatchQueue.main.async { MacScreens.letGoForLock(); MacScreens.yieldToGlasses() }
        }
        chooseWorld()
        // No computer is connected to as Spatiand starts, nor after the glasses (`chooseWorld`): by hand, from the
        // menu's Computers. The owner, 2027-01-01: a window with something secret in it must not open on the
        // desktop unasked.
        // The host and the room are up, if they are to be: the link this was started for, and those since.
        MacLinks.shared.begin()
    }

    /// One of the Deck's buttons, pressed and let go: 0 the settings, 1 the launcher.
    private static func press(_ control: Int32) {
        sp_control(control, true)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { sp_control(control, false) }
    }

    /// With glasses, the room: the Deck's compositor, in the glasses. Without, windows on this
    /// Mac. Never both: a host shows its windows to one viewer, and the room is its own.
    private func chooseWorld() {
        Model.shared.glassesOn = false
        if glassesWanted() {
            guard !Room.shared.inGlasses else { return }
            Model.shared.disconnect()
            Room.shared.start()
        } else {
            // The session goes on without the glasses; see `Room.leaveGlasses`.
            if Room.shared.inGlasses { Room.shared.leaveGlasses() }
            // **And no computer is connected to from here**: its windows were in the room, and one with something
            // secret in it is not to open on the desktop unasked because the glasses came off (the owner,
            // 2027-01-01). Connected to again by hand, from the menu (`buildComputers`).
        }
    }

    /// The icon says which world Spatiand is in: dimmed with nothing plugged in, normal with
    /// glasses.
    private func refreshIcon() {
        let listening = MacDictation.shared.listening
        item.button?.appearsDisabled = !glasses.isPluggedIn && !listening
        item.button?.image = NSImage(systemSymbolName: listening ? "mic.fill" : "eyeglasses", accessibilityDescription: "Spatiand")
        if glassesWanted() != Room.shared.inGlasses { chooseWorld() }
    }

    /// This Mac's windows, as of the last time the menu opened.
    private var macList: [MacWindowInfo] = []

    /// Glasses plugged in, and the owner has not said to keep everything on the Mac.
    private func glassesWanted() -> Bool {
        glasses.isPluggedIn && Settings.presentation == .automatic && !screenLocked
    }

    /// Whether macOS's lock screen is up: the glasses are macOS's then.
    private var screenLocked = false

    private func locked(_ now: Bool) {
        guard now != screenLocked else { return }
        screenLocked = now
        MacHost.shared.macLocked = now
        print("screens: the Mac is \(now ? "locked; the glasses are given its lock screen" : "unlocked")")
        if now {
            if Room.shared.inGlasses { Room.shared.leaveGlasses() }
            MacScreens.letGoForLock()
            MacScreens.yieldToGlasses()
        } else {
            chooseWorld()
        }
    }

    // MARK: the menu, rebuilt each time it opens so it is never out of date

    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()

        let room = Room.shared
        let status = glasses.isPluggedIn
            ? (room.inGlasses ? "Glasses: " + room.status : "Glasses connected \u{2014} windows are on this Mac")
            : "No glasses \u{2014} windows are on this Mac"
        add(menu, status, enabled: false)
        if room.inGlasses {
            if !RoomTap.allowed(ask: false) {
                let ask = NSMenuItem(title: "Allow Accessibility, for the mouse and keyboard in the glasses\u{2026}", action: #selector(allowControl), keyEquivalent: "")
                ask.target = self
                menu.addItem(ask)
            }
            let hold = NSMenuItem(title: RoomTap.shared.holding ? "Give the mouse and keyboard back to this Mac (Ctrl-Option-G)" : "Use this Mac\u{2019}s mouse and keyboard in the glasses (Ctrl-Option-G)",
                                  action: #selector(toggleCapture), keyEquivalent: "")
            hold.target = self
            menu.addItem(hold)
            let centre = NSMenuItem(title: "Recentre the view (Ctrl-Option-R)", action: #selector(recentre), keyEquivalent: "")
            centre.target = self
            menu.addItem(centre)
        }
        // Dictation (the keyboard's mic key) and a host's applications listen through it. Asked
        // for here, where macOS's question can be seen and answered: asked for in the room, it
        // would appear on a screen the buddy cannot see, with the mouse the room's.
        if AVCaptureDevice.authorizationStatus(for: .audio) != .authorized {
            let ask = NSMenuItem(title: "Allow the microphone, for dictation\u{2026}", action: #selector(allowMicrophone), keyEquivalent: "")
            ask.target = self
            menu.addItem(ask)
        }
        let dictation = NSMenuItem(
            title: room.inGlasses ? "Dictation (in the glasses: the keyboard\u{2019}s mic key)" : "Dictation: type what I say into the front window",
            action: room.inGlasses ? nil : #selector(toggleDictation), keyEquivalent: "")
        dictation.target = self
        dictation.state = MacDictation.shared.enabled ? .on : .off
        menu.addItem(dictation)
        menu.addItem(.separator())

        if room.inGlasses {
            let macs = NSMenuItem(title: "Bring a window of this Mac into the glasses", action: nil, keyEquivalent: "")
            let sub = NSMenu()
            if !MacWindows.allowed(ask: false) {
                let ask = NSMenuItem(title: "Allow Screen Recording\u{2026}", action: #selector(allowCapture), keyEquivalent: "")
                ask.target = self
                sub.addItem(ask)
            } else if macList.isEmpty {
                let none = NSMenuItem(title: "No windows to show", action: nil, keyEquivalent: "")
                none.isEnabled = false
                sub.addItem(none)
            }
            for (i, info) in macList.prefix(30).enumerated() {
                let entry = NSMenuItem(title: info.app + (info.title.isEmpty ? "" : " \u{2014} " + String(info.title.prefix(40))),
                                       action: #selector(bringMacWindow(_:)), keyEquivalent: "")
                entry.target = self
                entry.tag = i
                entry.state = RoomWindows.shared.has(info.windowID) ? .on : .off
                sub.addItem(entry)
            }
            macs.submenu = sub
            menu.addItem(macs)
            // For the next time the menu opens: asking takes a moment, and a menu cannot wait.
            Task { @MainActor in self.macList = await MacWindows.list() }
        } else {
            buildComputers(menu)
        }
        menu.addItem(.separator())

        // The session's windows waiting while the glasses are off: each brought to the Mac when
        // asked for, the one that was in use first.
        let parked = Room.shared.parked
        if !parked.isEmpty {
            add(menu, "Waiting for the glasses:", enabled: false)
            for window in parked {
                let entry = NSMenuItem(title: (window.active ? "Show \u{201C}\(window.title)\u{201D} on this Mac" : "    \(window.title)"),
                                       action: #selector(pullToMac(_:)), keyEquivalent: "")
                entry.target = self
                entry.representedObject = window.id
                menu.addItem(entry)
            }
            menu.addItem(.separator())
        }

        // Spatiand's own applications: in the room with the glasses, as this Mac's windows without.
        let own = Room.ownApps
        if !own.isEmpty {
            let apps = NSMenuItem(title: "Spatiand App", action: nil, keyEquivalent: "")
            let appsMenu = NSMenu()
            for name in own {
                let entry = NSMenuItem(title: name, action: #selector(openOwnApp(_:)), keyEquivalent: "")
                entry.target = self
                entry.representedObject = name
                appsMenu.addItem(entry)
            }
            apps.submenu = appsMenu
            menu.addItem(apps)
        }

        let present = NSMenuItem(title: "Show windows", action: nil, keyEquivalent: "")
        let presentMenu = NSMenu()
        for choice in Presentation.allCases {
            let entry = NSMenuItem(title: choice.title, action: #selector(choosePresentation(_:)), keyEquivalent: "")
            entry.target = self
            entry.representedObject = choice.rawValue
            entry.state = Settings.presentation == choice ? .on : .off
            presentMenu.addItem(entry)
        }
        present.submenu = presentMenu
        menu.addItem(present)

        buildHost(menu)

        let audio = NSMenuItem(title: "Sound output", action: nil, keyEquivalent: "")
        let audioMenu = NSMenu()
        let follow = NSMenuItem(title: "Same as this Mac", action: #selector(chooseOutput(_:)), keyEquivalent: "")
        follow.target = self
        follow.state = Settings.audioOutputUID == nil ? .on : .off
        audioMenu.addItem(follow)
        audioMenu.addItem(.separator())
        for device in AudioDevices.outputs() {
            let entry = NSMenuItem(title: device.name, action: #selector(chooseOutput(_:)), keyEquivalent: "")
            entry.target = self
            entry.representedObject = device.uid
            entry.state = Settings.audioOutputUID == device.uid ? .on : .off
            audioMenu.addItem(entry)
        }
        audio.submenu = audioMenu
        menu.addItem(audio)

        menu.addItem(.separator())
        let preferences = NSMenuItem(title: "Settings\u{2026}", action: #selector(openSettings), keyEquivalent: ",")
        preferences.target = self
        menu.addItem(preferences)
        let restart = NSMenuItem(title: "Restart Spatiand", action: #selector(restartApp), keyEquivalent: "")
        restart.target = self
        menu.addItem(restart)
        let quit = NSMenuItem(title: "Quit Spatiand", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        menu.addItem(quit)
    }

    /// Quits as Quit does, and a shell left behind opens the app again once this one is gone.
    @objc private func restartApp() {
        let opener = Process()
        opener.executableURL = URL(fileURLWithPath: "/bin/sh")
        opener.arguments = ["-c", "while kill -0 \(getpid()) 2>/dev/null; do sleep 0.2; done; open \"$0\"", Bundle.main.bundlePath]
        try? opener.run()
        NSApp.terminate(nil)
    }

    /// This Mac as a computer other devices can use the windows of.
    private func buildHost(_ menu: NSMenu) {
        let host = MacHost.shared
        let top = NSMenuItem(title: "Let other devices use this Mac\u{2019}s windows", action: #selector(toggleHost), keyEquivalent: "")
        top.target = self
        top.state = host.running ? .on : .off
        menu.addItem(top)
        guard host.running else { return }
        add(menu, "   \(host.status) \u{2014} \(host.address)", enabled: false)
        if !MacWindows.allowed(ask: false) {
            let ask = NSMenuItem(title: "   Allow Screen Recording\u{2026}", action: #selector(allowCapture), keyEquivalent: "")
            ask.target = self
            menu.addItem(ask)
        }
        if !MacInput.allowed(ask: false) {
            let ask = NSMenuItem(title: "   Allow Accessibility, to be clicked and typed into\u{2026}", action: #selector(allowControl), keyEquivalent: "")
            ask.target = self
            menu.addItem(ask)
        }
        let pairing = NSMenuItem(title: host.pairing ? "   Stop letting a new device pair" : "   Let a new device pair (two minutes)",
                                 action: #selector(togglePairing), keyEquivalent: "")
        pairing.target = self
        menu.addItem(pairing)
        buildDevices(menu)
    }

    /// The owner's devices, each of which can be taken off every machine's list from here: the one way to forget
    /// one. (Forgotten by this Mac alone, it was back with the list's next change.)
    private func buildDevices(_ menu: NSMenu) {
        guard let raw = sp_roster_json() else { return }
        defer { sp_settings_free(raw) }
        let entries = ((try? JSONSerialization.jsonObject(with: Data(String(cString: raw).utf8))) as? [[String: Any]]) ?? []
        let members = entries.filter { ($0["removed_ms"] as? NSNumber)?.intValue ?? 0 == 0 }
        guard !members.isEmpty else { return }
        let top = NSMenuItem(title: "   Your devices", action: nil, keyEquivalent: "")
        let list = NSMenu()
        for entry in members {
            let fp = entry["fp"] as? String ?? ""
            let name = entry["name"] as? String ?? ""
            let item = NSMenuItem(title: "Remove \(name.isEmpty ? "unnamed " + fp.prefix(8) : name)\u{2026}", action: #selector(removeDevice(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = fp
            list.addItem(item)
        }
        top.submenu = list
        menu.addItem(top)
    }

    @objc private func removeDevice(_ item: NSMenuItem) {
        guard let fp = item.representedObject as? String else { return }
        if removalAgreed(String(item.title.dropFirst("Remove ".count).dropLast())) { _ = sp_roster_remove(fp) }
    }

    /// The owner's yes to taking a device, or a computer, off all their machines.
    private func removalAgreed(_ name: String) -> Bool {
        let alert = NSAlert()
        alert.messageText = name
        alert.informativeText = "Remove it from all your machines? It loses its windows and sync at once, and can no longer ask SpatiKey. What it has already copied stays on it, so change any passwords it could see if it was lost."
        alert.addButton(withTitle: "Remove")
        alert.addButton(withTitle: "Cancel")
        NSApp.activate(ignoringOtherApps: true)
        return alert.runModal() == .alertFirstButtonReturn
    }

    @objc private func toggleHost() {
        Settings.hostEnabled.toggle()
        if Settings.hostEnabled { MacHost.shared.start() } else { MacHost.shared.stop() }
    }
    @objc private func togglePairing() {
        if MacHost.shared.pairing { MacHost.shared.closePairing() } else { MacHost.shared.openPairing() }
    }
    @objc private func allowControl() { _ = MacInput.allowed(ask: true) }

    private func buildComputers(_ menu: NSMenu) {
        let model = Model.shared
        add(menu, "Computers", enabled: false)
        if Hosts.all.isEmpty { add(menu, "   None paired yet", enabled: false) }
        for host in Hosts.all {
            // (Not one that was disconnected, by hand or for the glasses: it is kept, and was said to be connecting
            // for ever, with no way to connect to it again.)
            let isCurrent = model.host == host && (model.wantConnection || model.takenOver)
            let state = isCurrent ? (model.connected ? "  \u{2014} connected" : model.takenOver ? "  \u{2014} in use on another device" : "  \u{2014} connecting\u{2026}") : ""
            let entry = NSMenuItem(title: "   " + host.name + state, action: nil, keyEquivalent: "")
            let sub = NSMenu()
            if isCurrent, model.takenOver, !model.connected {
                let join = NSMenuItem(title: "Take the windows back", action: #selector(connectHost(_:)), keyEquivalent: "")
                join.target = self
                join.representedObject = host.fingerprint
                sub.addItem(join)
            } else if isCurrent {
                if model.connected {
                    for app in model.apps {
                        let open = NSMenuItem(title: "Open " + app.name, action: #selector(openApp(_:)), keyEquivalent: "")
                        open.target = self
                        open.representedObject = app.id
                        sub.addItem(open)
                    }
                    sub.addItem(.separator())
                }
                let leave = NSMenuItem(title: "Disconnect", action: #selector(disconnect), keyEquivalent: "")
                leave.target = self
                sub.addItem(leave)
            } else {
                let join = NSMenuItem(title: "Connect", action: #selector(connectHost(_:)), keyEquivalent: "")
                join.target = self
                join.representedObject = host.fingerprint
                sub.addItem(join)
            }
            sub.addItem(.separator())
            let forget = NSMenuItem(title: "Forget this computer\u{2026}", action: #selector(forgetHost(_:)), keyEquivalent: "")
            forget.target = self
            forget.representedObject = host.fingerprint
            sub.addItem(forget)
            entry.submenu = sub
            menu.addItem(entry)
        }
        let add = NSMenuItem(title: "   Add a computer\u{2026}", action: #selector(addComputer), keyEquivalent: "")
        add.target = self
        menu.addItem(add)

        menu.addItem(.separator())
        self.add(menu, "Windows", enabled: false)
        let open = model.openWindows
        if open.isEmpty { self.add(menu, "   Nothing open", enabled: false) }
        for window in open {
            let entry = NSMenuItem(title: "   " + window.title, action: #selector(raiseWindow(_:)), keyEquivalent: "")
            entry.target = self
            entry.tag = Int(window.id)
            menu.addItem(entry)
        }
    }

    @objc private func allowCapture() { _ = MacWindows.allowed(ask: true) }
    @objc private func toggleDictation() {
        MacDictation.shared.enabled.toggle()
    }

    @objc private func allowMicrophone() {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .audio) { granted in
                DispatchQueue.main.async { sp_microphone_allowed(granted) }
            }
        default:
            // Once refused, macOS does not ask again: only its settings can change it.
            if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone") {
                NSWorkspace.shared.open(url)
            }
        }
    }
    @objc private func bringMacWindow(_ sender: NSMenuItem) {
        guard sender.tag < macList.count else { return }
        RoomWindows.shared.bring(macList[sender.tag])
    }

    @objc private func toggleCapture() {
        if !RoomTap.shared.holding, !RoomTap.allowed(ask: true) { return }
        RoomTap.shared.toggle()
    }
    @objc private func recentre() { sp_recentre() }
    @objc private func openSettings() { settings.show() }
    @objc private func addComputer() { pairing.ask() }
    @objc private func disconnect() { Model.shared.disconnect() }
    @objc private func pullToMac(_ sender: NSMenuItem) {
        if let id = sender.representedObject as? UInt32 { Room.shared.pullToMac(id) }
    }
    @objc private func openOwnApp(_ sender: NSMenuItem) {
        if let name = sender.representedObject as? String { Room.shared.openOwn(name) }
    }
    @objc private func openApp(_ sender: NSMenuItem) {
        if let id = sender.representedObject as? String, let app = Model.shared.apps.first(where: { $0.id == id }) {
            Model.shared.launch(app)
        }
    }
    @objc private func connectHost(_ sender: NSMenuItem) {
        if let fp = sender.representedObject as? String, let host = Hosts.all.first(where: { $0.fingerprint == fp }) {
            Model.shared.connect(host)
        }
    }
    @objc private func forgetHost(_ sender: NSMenuItem) {
        if let fp = sender.representedObject as? String, let host = Hosts.all.first(where: { $0.fingerprint == fp }) {
            // From every machine of the owner's, as the room forgets one: by this Mac alone, their list brought it back.
            guard removalAgreed(host.name) else { return }
            _ = sp_roster_remove(host.fingerprint)
            Model.shared.forget(host)
        }
    }
    @objc private func raiseWindow(_ sender: NSMenuItem) { Model.shared.raise(UInt16(sender.tag)) }

    private func add(_ menu: NSMenu, _ title: String, enabled: Bool) {
        let entry = NSMenuItem(title: title, action: nil, keyEquivalent: "")
        entry.isEnabled = enabled
        menu.addItem(entry)
    }

    @objc private func choosePresentation(_ sender: NSMenuItem) {
        if let raw = sender.representedObject as? String, let choice = Presentation(rawValue: raw) {
            Settings.presentation = choice
            chooseWorld()
        }
    }

    @objc private func chooseOutput(_ sender: NSMenuItem) {
        Settings.audioOutputUID = sender.representedObject as? String
        AudioOut.shared.applyDevice()
        let device = AudioDevices.outputs().first { $0.uid == Settings.audioOutputUID }
        sp_audio_output(Int32(bitPattern: device?.id ?? 0))
    }
}

if let data = try? JSONSerialization.data(withJSONObject: Array(CommandLine.arguments.dropFirst())),
   let text = String(data: data, encoding: .utf8), sp_roster_command_line(text) != 0 {
    exit(0)
}
// What the list decides for one program's windows, and what a capture holds: no room is made (`MacWindowTests`).
if CommandLine.arguments.contains("--selftest-window-rule") { exit(MacWindowRule.check() == 0 ? 0 : 1) }
for (mode, body) in [("--selftest-list", MacWindowTests.list), ("--selftest-window-mode", MacWindowTests.windowMode)] {
    if let at = CommandLine.arguments.firstIndex(of: mode), let named = CommandLine.arguments.dropFirst(at + 1).first {
        MacWindowTests.run { await body(named) }
    }
}
if CommandLine.arguments.contains("--selftest") {
    print("outputs:")
    let current = AudioDevices.systemDefault()
    for d in AudioDevices.outputs() {
        print("  \(d.name)\(d == current ? "  (this Mac's)" : "")")
    }
    let watcher = GlassesWatcher()
    watcher.start()
    // Matching callbacks for devices already present arrive as the run loop turns.
    RunLoop.main.run(until: Date().addingTimeInterval(1.0))
    print("glasses plugged in: \(watcher.isPluggedIn) (\(watcher.count))")
    print("show windows: \(Settings.presentation.title)")
    exit(0)
}

if let at = CommandLine.arguments.firstIndex(of: "--selftest-session") {
    // --selftest-session <address> <fingerprint> <app> [seconds]
    let args = Array(CommandLine.arguments[(at + 1)...])
    guard args.count >= 3 else { print("usage: --selftest-session <address> <fingerprint> <app> [seconds]"); exit(2) }
    let dir = NSString("~/Library/Application Support/Spatiand/identity").expandingTildeInPath
    let test = SessionTest(identityDir: dir, output: "/tmp/spatiand-selftest.png")
    exit(test.run(address: args[0], fingerprint: args[1], app: args[2], seconds: Double(args.count > 3 ? args[3] : "") ?? 8))
}

if let at = CommandLine.arguments.firstIndex(of: "--add-host") {
    // --add-host <name> <address> <fingerprint>: a computer this Mac is already paired with.
    let args = Array(CommandLine.arguments[(at + 1)...])
    guard args.count >= 3 else { print("usage: --add-host <name> <address> <fingerprint>"); exit(2) }
    Hosts.add(PairedHost(name: args[0], address: args[1], fingerprint: args[2]))
    print("known computers: \(Hosts.all.map(\.name).joined(separator: ", "))")
    exit(0)
}


if let at = CommandLine.arguments.firstIndex(of: "--preview") {
    // --preview [seconds] [application.app]: the room in a window on this Mac, with stand-in
    // glasses, for looking at without wearing anything. With an application, its windows are
    // brought in. A picture of it is saved every few seconds (~/screenshots).
    let args = Array(CommandLine.arguments[(at + 1)...])
    let seconds = Double(args.first ?? "") ?? 20
    setenv("SPATIAND_HMD", "null", 1)
    // Its own preferences, so that looking at it changes nothing of the owner's.
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        // The stand-in glasses do not know which way up they are, and ask; B says never mind.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
            sp_control(3, true)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { sp_control(3, false) }
        }
        if args.count > 1 {
            DispatchQueue.main.asyncAfter(deadline: .now() + 2) { Room.shared.launch(path: args[1]) }
        }
        let shots = Timer(timeInterval: 4, repeats: true) { _ in sp_screenshot() }
        RunLoop.main.add(shots, forMode: .common)
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) {
            Room.shared.stop()
            exit(0)
        }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-notice-room") {
    // The room in a window, a notification posted, and a picture of the room with it on show.
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        after(1.5) { sp_control(3, true); after(0.1) { sp_control(3, false) } }
        after(3) {
            let script = Process()
            script.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
            script.arguments = ["-e", "display notification \"Lunch is at one, at the usual place.\" with title \"Spatiand test\""]
            try? script.run()
        }
        after(6) { sp_screenshot() }
        after(9) { Room.shared.stop(); exit(0) }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-reminder") {
    // NotificationReminder's arithmetic: which stretch of the log each look reads, and how often.
    let start = Date(timeIntervalSince1970: 1_000_000)
    var failed = 0
    func check(_ ok: Bool, _ what: String) { print("\(ok ? "PASSED" : "FAILED"): \(what)"); if !ok { failed += 1 } }
    check(NotificationReminder.lookStart(previous: nil, started: start) == start, "the first look reads from the app's start")
    let previous = start.addingTimeInterval(3600)
    check(NotificationReminder.lookStart(previous: previous, started: start) == previous.addingTimeInterval(-NotificationReminder.margin),
          "a later look reads only since the previous one, with the margin")
    check(NotificationReminder.lookStart(previous: start.addingTimeInterval(5), started: start) == start, "never before the app's start")
    check(NotificationReminder.delay(afterClean: 1) == NotificationReminder.every, "every 3 minutes at first")
    check(NotificationReminder.delay(afterClean: NotificationReminder.cleanBeforeBackingOff - 1) == NotificationReminder.every, "still 3 minutes before backing off")
    check(NotificationReminder.delay(afterClean: NotificationReminder.cleanBeforeBackingOff) == NotificationReminder.backedOff, "every 30 minutes after ten clean looks")
    check(NotificationReminder.logTime(start).count == 19, "log show's time form: \(NotificationReminder.logTime(start))")
    check(NotificationReminder.mutedIn("2026-11-18 10:00:00.0 Df NotificationCenter[512:1] banner muted by display state (displayShared)"), "a muted line is found")
    check(!NotificationReminder.mutedIn("Filtering the log data using \"eventMessage CONTAINS muted by display state (displayShared)\""), "log's own predicate line is not")
    // The real log since a minute ago, read as a look does (true or false, but no hang).
    let read = NotificationReminder.muted(from: Date().addingTimeInterval(-60))
    print("the last minute's log: \(read ? "muted banners" : "none muted")")
    exit(failed == 0 ? 0 : 1)
}

if CommandLine.arguments.contains("--selftest-notice") {
    // Post a notification of our own and say what is read of the banner it makes.
    let script = Process()
    script.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
    script.arguments = ["-e", "display notification \"The words of the test.\" with title \"Spatiand test\" subtitle \"A subtitle\""]
    try? script.run()
    print("accessibility allowed: \(AXIsProcessTrusted())")
    for attempt in 0..<12 {
        usleep(500_000)
        let found = Notices.banners()
        print("look \(attempt): \(found.count) banner(s) \(found.map { $0.1 })")
        if !found.isEmpty { break }
        if attempt == 4 { print(Notices.tree()) }
    }
    exit(0)
}

if let at = CommandLine.arguments.firstIndex(of: "--virtual-screen-only") {
    // The virtual screen alone, as the room makes it on a Mac whose only screen is the glasses
    // (MacScreens.leadIfAlone), for the given number of seconds (90 if none) and no room over
    // it: for macOS's question the first time it appears -- mirror it or extend the desktop
    // onto it, which macOS then remembers -- and to look at the arrangement.
    let seconds = CommandLine.arguments.dropFirst(at + 1).first.flatMap(Double.init) ?? 90
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    DispatchQueue.main.async {
        if let glasses = GlassesScreen.findDisplay() {
            print("screen: the glasses are display \(glasses); made main: \(MacScreens.leadIfAlone(besides: glasses))")
        } else if let made = MacScreens.resolve(MacScreens.virtualToBe) {
            print("screen: no glasses; the virtual screen is display \(made)")
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { exit(0) }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-screen") {
    // The room in a window and a screen of this Mac's brought into it: the first it has, or
    // with --virtual one made for the purpose. A picture is saved (~/screenshots).
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        after(1.5) { sp_control(3, true); after(0.1) { sp_control(3, false) } }
        after(3) {
            let screens = MacScreens.list(excluding: nil)
            let virtual = CommandLine.arguments.contains("--virtual")
            guard let info = screens.first(where: { ($0.display == MacScreens.virtualToBe) == virtual }) else { print("screen: FAILED, none"); return }
            print("screen: bringing \(info.title)")
            RoomWindows.shared.bring(info)
        }
        after(10) { sp_screenshot() }
        after(13) { Room.shared.stop(); exit(0) }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-screen-windows") {
    // **A screen in the room stands for the windows on it, and there the Mac is left alone.**
    // The room in a window; the virtual screen made the main one (as on a Mac whose only screen
    // is the glasses) or, with another screen here, this Mac's main screen; TextEdit's windows
    // opened, brought forward and given the keys, with the screen out of the room and in it.
    // Each step says PASSED or FAILED. Run with SPATIAND_TEST_ONLY_BUNDLE=com.apple.TextEdit,
    // so that nothing else of the Mac's is in the test's room; TextEdit is quit at the end if
    // the test started it. With --sizes the virtual screen is then given other sizes, as
    // macOS's Displays settings give them, and its picture has to follow.
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    let textEdit = "com.apple.TextEdit"
    let folder = NSTemporaryDirectory() + "spatiand-screen-test"
    try? FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
    for name in ["first", "second", "third"] { try? "a file of the test's\n".write(toFile: folder + "/spatiand-\(name).txt", atomically: true, encoding: .utf8) }
    let wasRunning = !NSRunningApplication.runningApplications(withBundleIdentifier: textEdit).isEmpty
    let frontBefore = NSWorkspace.shared.frontmostApplication
    var failures = 0
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    func check(_ what: String, _ good: Bool) { if !good { failures += 1 }; print("screen windows: \(good ? "PASSED" : "FAILED") \(what)") }
    func open(_ arguments: [String]) { let p = Process(); p.executableURL = URL(fileURLWithPath: "/usr/bin/open"); p.arguments = arguments; try? p.run(); p.waitUntilExit() }
    func window(_ name: String) -> CGWindowID? {
        for w in (CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]) ?? [] {
            if (w[kCGWindowOwnerName as String] as? String) == "TextEdit", (w[kCGWindowName as String] as? String)?.contains("spatiand-\(name)") == true { return w[kCGWindowNumber as String] as? CGWindowID }
        }
        return nil
    }
    func shown(_ name: String) -> Bool { window(name).map { RoomWindows.shared.has($0) } ?? false }
    func front() -> String { NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "?" }
    func finish() {
        Room.shared.stop()
        if !wasRunning { NSRunningApplication.runningApplications(withBundleIdentifier: textEdit).forEach { $0.terminate() } }
        frontBefore?.activate(options: [])
        try? FileManager.default.removeItem(atPath: folder)
        print("screen windows: \(failures == 0 ? "ALL PASSED" : "\(failures) FAILED")")
        after(1.5) { exit(failures == 0 ? 0 : 1) }
    }
    DispatchQueue.main.async {
        var screen: MacWindowInfo?
        // Without both, nothing below can be told: windows are neither listed nor asked about.
        print("screen windows: Accessibility \(AXIsProcessTrusted() ? "allowed" : "NOT allowed"), Screen Recording \(CGPreflightScreenCaptureAccess() ? "allowed" : "NOT allowed")")
        if let glasses = GlassesScreen.findDisplay() {
            print("screen windows: the glasses are display \(glasses); the virtual screen made the main one: \(MacScreens.leadIfAlone(besides: glasses))")
        }
        Room.shared.start(preview: true)
        after(1.5) { sp_control(3, true); after(0.1) { sp_control(3, false) } }
        // 1. With no screen in the room, a window opened comes out.
        after(4) { open(["-a", "TextEdit", folder + "/spatiand-first.txt"]) }
        after(10) { check("with no screen in the room, a window opened comes out", shown("first")) }
        // 2. The screen it is on comes out: the window is put away.
        after(11) {
            let main = CGMainDisplayID()
            screen = MacScreens.list(excluding: nil).first { MacScreens.current($0.display ?? 0) == main }
            guard let screen else { print("screen windows: FAILED, the main display \(main) is not among the screens"); failures += 1; return }
            print("screen windows: bringing the screen \(screen.title)")
            RoomWindows.shared.bring(screen)
        }
        after(15) {
            check("the screen is on show", RoomWindows.shared.screenOnShow)
            check("the window on it is put away", !shown("first"))
            // The keys to nothing of the Mac's, as when a window of the room's own has them:
            // the case in which a window brought to the front came out of the screen.
            RoomWindows.shared.asked(Int32(SP_WINDOW_FOCUS), id: 0, a: 0, b: 0, c: 0)
        }
        // 3. A window opened on the screen stays in the screen.
        after(16) { open(["-a", "TextEdit", folder + "/spatiand-second.txt"]) }
        after(22) { check("a window opened on a screen that is in the room does not come out", window("second") != nil && !shown("second")) }
        // 4. Nor one the Mac brings to the front there.
        after(23) { open(["-a", "Finder"]) }
        after(26) { open(["-a", "TextEdit"]) }
        after(31) { check("a window the Mac brings to the front on that screen does not come out", !shown("first") && !shown("second")) }
        // 5. One brought out by hand comes out, and is not made the Mac's front application for it.
        after(32) { open(["-a", "Finder"]) }
        after(35) {
            Task {
                guard let id = window("second"), let info = await MacWindows.list().first(where: { $0.windowID == id }) else { print("screen windows: FAILED, no second window to bring"); failures += 1; return }
                RoomWindows.shared.bring(info)
            }
        }
        after(39) {
            check("a window chosen by hand comes out beside its screen", shown("second"))
            check("given the room's keys, it is not brought forward on the Mac (front: \(front()))", front() != textEdit)
            // 6. Typed in (an arrow key, which changes nothing), it is.
            if let id = window("second").flatMap({ RoomWindows.shared.roomID(of: $0) }) {
                RoomWindows.shared.asked(Int32(SP_WINDOW_KEY), id: id, a: 0x7B, b: 1, c: 0)
                RoomWindows.shared.asked(Int32(SP_WINDOW_KEY), id: id, a: 0x7B, b: 0, c: 0)
            }
        }
        after(41) { check("typed in, it is brought forward (front: \(front()))", front() == textEdit) }
        // 7. The screen put away: the window put away for it is back, and the room brings forward again.
        after(42) {
            if let id = RoomWindows.shared.shownWindow(bundle: MacScreens.bundle)?.id { sp_window_hide(id) } else { print("screen windows: FAILED, no screen on show to put away"); failures += 1 }
        }
        after(46) {
            check("the screen put away, the window put away for it is back", shown("first"))
            check("no screen is on show", !RoomWindows.shared.screenOnShow)
            open(["-a", "Finder"])
        }
        after(49) {
            if let id = window("first").flatMap({ RoomWindows.shared.roomID(of: $0) }) { RoomWindows.shared.asked(Int32(SP_WINDOW_FOCUS), id: id, a: 0, b: 0, c: 0) }
        }
        after(51) { check("with no screen in the room, a window given the keys is brought forward at once (front: \(front()))", front() == textEdit) }
        after(52) { open(["-a", "TextEdit", folder + "/spatiand-third.txt"]) }
        after(58) {
            check("and a window opened comes out again", shown("third"))
            sp_screenshot()
            guard CommandLine.arguments.contains("--sizes"), let screen else { finish(); return }
            // 8. The screen back in the room, and given other sizes.
            RoomWindows.shared.bring(screen)
            let sizes = [(2560, 1440), (3840, 2160), (7680, 2160), (1920, 1080)]
            let was = Defaults.store.string(forKey: "virtualScreen")
            for (i, size) in sizes.enumerated() {
                after(5 + Double(i) * 7) {
                    guard let display = MacScreens.virtualDisplay else { check("there is a virtual screen to resize", false); return }
                    // As macOS's Displays settings do it: the display's mode set, by nobody Spatiand knows
                    // (for this login only: a test leaves nothing in what macOS remembers of the displays).
                    let options = [kCGDisplayShowDuplicateLowResolutionModes: true] as CFDictionary
                    let mode = ((CGDisplayCopyAllDisplayModes(display, options) as? [CGDisplayMode]) ?? []).first { $0.width == size.0 && $0.height == size.1 && $0.pixelWidth == size.0 }
                    var config: CGDisplayConfigRef?
                    guard let mode, CGBeginDisplayConfiguration(&config) == .success else { check("the virtual screen offers \(size.0)x\(size.1)", false); return }
                    CGConfigureDisplayWithDisplayMode(config, display, mode, nil)
                    check("the virtual screen takes \(size.0)x\(size.1)", CGCompleteDisplayConfiguration(config, .forSession) == .success)
                }
                after(5 + Double(i) * 7 + 5) {
                    let bounds = MacScreens.virtualDisplay.map { CGDisplayBounds($0) } ?? .zero
                    let info = RoomWindows.shared.shownWindow(bundle: MacScreens.bundle)
                    check("the screen is \(size.0)x\(size.1) (it is \(Int(bounds.width))x\(Int(bounds.height))) and still on show", Int(bounds.width) == size.0 && Int(bounds.height) == size.1 && info != nil)
                    check("the size is kept (\(Defaults.store.string(forKey: "virtualScreen") ?? "none"))", Defaults.store.string(forKey: "virtualScreen") == "\(size.0)x\(size.1)")
                    sp_screenshot()
                }
            }
            after(5 + Double(sizes.count) * 7 + 1) {
                if let was { Defaults.store.set(was, forKey: "virtualScreen") } else { Defaults.store.removeObject(forKey: "virtualScreen") }
                finish()
            }
        }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-windows") {
    // The room in a window, and its list of windows opened (the settings, then Windows): every
    // window open on this Mac should be in it, put away. A picture is saved (~/screenshots).
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    func press(_ control: Int32, at time: Double) { after(time) { sp_control(control, true); after(0.08) { sp_control(control, false) } } }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        press(3, at: 1.5)
        press(0, at: 4.0)
        // How far down the settings the list of windows is: it moves as rows are added above it.
        let down = Int(ProcessInfo.processInfo.environment["SPATIAND_TEST_STEPS"] ?? "") ?? 5
        for step in 0..<down { press(7, at: 4.5 + Double(step) * 0.3) }
        press(2, at: 6.6)
        after(7.5) { sp_screenshot() }
        // With --and-choose, the first window in the list is brought out: its picture should be
        // in the second screenshot.
        if CommandLine.arguments.contains("--and-choose") {
            press(2, at: 9.0)
            after(13) { sp_screenshot() }
            after(16) { Room.shared.stop(); exit(0) }
        } else {
            after(10) { Room.shared.stop(); exit(0) }
        }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-unplug") {
    // The glasses taken off and put on again, with stand-in glasses: SpatiQuill opened on the
    // Mac, taken into the room, put aside as the glasses go, pulled back to the Mac, and in the
    // room again -- the same process of it all the way. Each step said on standard output and
    // pictured (~/screenshots); exits 0 if every step was as it should be.
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    func quill() -> String {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/pgrep")
        p.arguments = ["-P", "\(getpid())", "spatiquill"]
        let out = Pipe()
        p.standardOutput = out
        try? p.run()
        p.waitUntilExit()
        return String(data: out.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    }
    var failed = false
    var first = ""
    func check(_ step: String, onMac: Int, parked: Int) {
        let now = quill(), mac = DeskWindows.shared.all.count, aside = Room.shared.parked.count
        if first.isEmpty { first = now }
        let ok = !now.isEmpty && now == first && mac == onMac && aside == parked
        if !ok { failed = true }
        print("\(ok ? "ok  " : "FAIL") \(step): SpatiQuill \(now.isEmpty ? "not running" : "pid " + now), \(mac) on the Mac (want \(onMac)), \(aside) put aside (want \(parked))")
    }
    // As the menu's icon does (App.refreshIcon): told of any change, it has the room leave the
    // glasses when they are not wanted. Without it this test never met the loop that crashed
    // Spatiand at every unplug, the room telling the icon of its leaving while still in them.
    var unplugged = false
    Room.shared.onChange = { if unplugged, Room.shared.inGlasses { Room.shared.leaveGlasses() } }
    DispatchQueue.main.async {
        Room.shared.openOwn("SpatiQuill")
        after(6) { check("opened without glasses", onMac: 1, parked: 0) }
        after(7) { Room.shared.start(preview: true) }
        after(8.5) { sp_control(3, true); after(0.1) { sp_control(3, false) } }
        after(12) { sp_screenshot(); check("glasses on", onMac: 0, parked: 0) }
        after(13) { unplugged = true; Room.shared.leaveGlasses() }
        after(15) { check("glasses off", onMac: 0, parked: 1) }
        after(16) { if let id = Room.shared.parked.first?.id { Room.shared.pullToMac(id) } }
        after(18) { check("pulled to the Mac", onMac: 1, parked: 0) }
        after(19) { unplugged = false; Room.shared.start(preview: true) }
        after(23) { sp_screenshot(); check("glasses on again", onMac: 0, parked: 0) }
        after(25) { Room.shared.stop(); exit(failed ? 1 : 0) }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-window-keys") {
    // The list of windows worked with the keyboard alone, as on a Mac with no pad: X hides, Y asks
    // to close, and Y held forces the application to quit. Shown only the application named by
    // SPATIAND_TEST_ONLY_BUNDLE, which should refuse to close, and which is killed: never run it
    // without that. Each step is said on standard output and pictured (~/screenshots).
    guard let bundle = ProcessInfo.processInfo.environment["SPATIAND_TEST_ONLY_BUNDLE"] else {
        print("--selftest-window-keys needs SPATIAND_TEST_ONLY_BUNDLE")
        exit(1)
    }
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    func press(_ control: Int32, at time: Double) { after(time) { sp_control(control, true); after(0.08) { sp_control(control, false) } } }
    func alive() -> Bool { !NSRunningApplication.runningApplications(withBundleIdentifier: bundle).isEmpty }
    let keyX: UInt16 = 0x07, keyY: UInt16 = 0x10
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        press(3, at: 1.5)
        press(0, at: 4.0)
        let down = Int(ProcessInfo.processInfo.environment["SPATIAND_TEST_STEPS"] ?? "") ?? 5
        for step in 0..<down { press(7, at: 4.5 + Double(step) * 0.3) }
        press(2, at: 6.6)
        after(8) { sp_screenshot(); print("the list, alive \(alive())") }
        after(9) { sp_key(keyX, true); after(0.08) { sp_key(keyX, false) } }
        after(10) { sp_screenshot(); print("X pressed, alive \(alive())") }
        after(11) { sp_key(keyY, true); after(0.08) { sp_key(keyY, false) } }
        after(13) { sp_screenshot(); print("Y tapped, alive \(alive())") }
        // Three seconds is not enough, and five is.
        after(14) { sp_key(keyY, true) }
        after(17) { sp_key(keyY, false); print("Y held 3 s, alive \(alive())") }
        after(18) { sp_key(keyY, true) }
        after(24) { sp_key(keyY, false); print("Y held 6 s, alive \(alive())") }
        after(26) { sp_screenshot(); Room.shared.stop(); exit(alive() ? 1 : 0) }
    }
    application.run()
}

if let at = CommandLine.arguments.firstIndex(of: "--selftest-click") {
    // --selftest-click [application.app]: the room in a window, an application's window brought
    // in, and the room's pointer -- which starts in the middle of the view, where the window is --
    // clicked twice. Pictures before and after are saved (~/screenshots). Moves the Mac's real
    // pointer and brings the application to the front: not for while the Mac is in use.
    let path = CommandLine.arguments.dropFirst(at + 1).first ?? "/System/Applications/Calculator.app"
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        after(1.5) { sp_control(3, true); after(0.1) { sp_control(3, false) } }
        after(2) { Room.shared.launch(path: path) }
        after(6) { sp_pointer(-17, 150, 0, 0, 0); sp_screenshot() }
        for press in [7.5, 8.5] {
            after(press) { sp_pointer(0, 0, 1, 0, 0); after(0.1) { sp_pointer(0, 0, 0, 0, 0) } }
        }
        after(10) { sp_screenshot() }
        after(13) { Room.shared.stop(); exit(0) }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-resize") {
    // The room in a window, the Dictionary brought in, and its window asked to be a new size
    // sixty times a second for two seconds, as a drag by its corner does. Says how long the real
    // window took to arrive at the last size asked for, and the longest the main thread -- where
    // the mouse comes in -- was kept waiting meanwhile.
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    var worstStall = 0.0
    var lastBeat = Date()
    let beat = Timer(timeInterval: 0.01, repeats: true) { _ in
        let now = Date()
        worstStall = max(worstStall, now.timeIntervalSince(lastBeat))
        lastBeat = now
    }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        after(1.5) { sp_control(3, true); after(0.1) { sp_control(3, false) } }
        after(2) { Room.shared.launch(path: "/System/Applications/Dictionary.app") }
        after(8) {
            guard let window = RoomWindows.shared.shownWindow(bundle: "com.apple.Dictionary") else {
                print("resize: FAILED, the Dictionary's window never came into the room")
                Room.shared.stop(); exit(1)
            }
            let scale = Double(NSScreen.main?.backingScaleFactor ?? 2)
            let before = MacWindows.currentFrame(window.info)?.size ?? .zero
            print("resize: the window is \(Int(before.width))x\(Int(before.height)) points")
            RunLoop.main.add(beat, forMode: .common)
            lastBeat = Date()
            worstStall = 0
            let started = Date()
            let last = CGSize(width: before.width + 120, height: before.height + 80)
            for step in 1...120 {
                after(Double(step) / 60) {
                    let w = Double(before.width) + Double(step), h = Double(before.height) + Double(step) * 2 / 3
                    RoomWindows.shared.asked(Int32(SP_WINDOW_RESIZE), id: window.id, a: w * scale, b: h * scale, c: 0)
                }
            }
            func settled(_ tries: Int) {
                let now = MacWindows.currentFrame(window.info)?.size ?? .zero
                let took = Date().timeIntervalSince(started)
                if abs(now.width - last.width) <= 2, abs(now.height - last.height) <= 2 {
                    print(String(format: "resize: PASSED, at %dx%d %.2f s after the drag began (the drag took 2.00); the main thread waited at most %.0f ms", Int(now.width), Int(now.height), took, worstStall * 1000))
                } else if tries > 0 {
                    after(0.1) { settled(tries - 1) }
                    return
                } else {
                    print(String(format: "resize: FAILED, still %dx%d after %.1f s, wanted %dx%d; the main thread waited at most %.0f ms", Int(now.width), Int(now.height), took, Int(last.width), Int(last.height), worstStall * 1000))
                }
                // And smaller again, which is where a black band was left.
                MacWindows.resize(window.info, toPoints: CGSize(width: before.width - 60, height: before.height - 120))
                after(3) {
                    NSRunningApplication(processIdentifier: window.info.pid)?.terminate()
                    after(1) { Room.shared.stop(); exit(0) }
                }
            }
            after(2.05) { settled(60) }
        }
    }
    application.run()
}

if let at = CommandLine.arguments.firstIndex(of: "--click-target") {
    PointerTest.target(file: CommandLine.arguments.dropFirst(at + 1).first ?? NSTemporaryDirectory() + "spatiand-clicks.txt")
}
if CommandLine.arguments.contains("--selftest-pointer") { PointerTest.run() }
if let at = CommandLine.arguments.firstIndex(of: "--drag-source") { DragTest.source(file: CommandLine.arguments[at + 1]) }
if let at = CommandLine.arguments.firstIndex(of: "--drop-target") { DragTest.target(report: CommandLine.arguments[at + 1]) }
if CommandLine.arguments.contains("--selftest-drag") { DragTest.run() }
if let at = CommandLine.arguments.firstIndex(of: "--trace-pointer") {
    // --trace-pointer [seconds]: the room in a window with this Mac's mouse the room's, and a
    // record kept of every movement of the mouse beside where the room's pointer went, for
    // finding where the two part company. Move the mouse about; Ctrl-Option-G gives it back.
    let seconds = Double(CommandLine.arguments.dropFirst(at + 1).first ?? "") ?? 30
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    let lock = NSLock()
    var lines: [String] = []
    let started = Date()
    func note(_ what: String) {
        lock.lock()
        lines.append(String(format: "%.4f,", Date().timeIntervalSince(started)) + what)
        lock.unlock()
    }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { sp_control(3, true); DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { sp_control(3, false) } }
        DispatchQueue.main.asyncAfter(deadline: .now() + 3) {
            // A window of this Mac's in the room, to point at: the click target, resizable.
            let helper = Process()
            helper.executableURL = Bundle.main.executableURL
            helper.arguments = ["--click-target", NSTemporaryDirectory() + "spatiand-clicks.txt"]
            try? helper.run()
            atexit_b { helper.terminate() }
            var target: MacWindowInfo?
            DispatchQueue.main.asyncAfter(deadline: .now() + 2) {
                Task {
                    target = await MacWindows.list().first { $0.title == PointerTest.title }
                    if let target { RoomWindows.shared.bring(target) }
                }
            }
            RoomTap.shared.install()
            RoomTap.shared.trace = { note("hand," + $0) }
            RoomTap.shared.hold(true)
            let sample = Timer(timeInterval: 0.005, repeats: true) { _ in
                var x: Float = 0, y: Float = 0
                sp_pointer_where(&x, &y)
                let inside = target.flatMap { RoomWindows.shared.pointerIn($0.windowID) }
                note("room,\(x),\(y),\(inside.map { "\($0.x),\($0.y)" } ?? ",")")
            }
            RunLoop.main.add(sample, forMode: .common)
            print("trace: the mouse is the room's for \(Int(seconds)) s; move it about")
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 3 + seconds) {
            RoomTap.shared.hold(false)
            let file = NSTemporaryDirectory() + "spatiand-trace.csv"
            lock.lock()
            try? lines.joined(separator: "\n").write(toFile: file, atomically: true, encoding: .utf8)
            lock.unlock()
            print("trace: \(lines.count) lines in \(file)")
            Room.shared.stop()
            exit(0)
        }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-sound-page") {
    // The room in a window, the settings opened and the sound devices' list chosen from them:
    // a picture is saved (~/screenshots). Nothing is switched.
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    func press(_ control: Int32, at time: Double) { after(time) { sp_control(control, true); after(0.08) { sp_control(control, false) } } }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        press(3, at: 1.5)
        press(0, at: 4.0)
        for step in 0..<7 { press(7, at: 4.5 + Double(step) * 0.3) }
        after(7.3) { sp_screenshot() }
        press(2, at: 8.2)
        after(10) { sp_screenshot() }
        after(12.5) { Room.shared.stop(); exit(0) }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-child") {
    // The room in a window and the click target in it; after a while the target hangs a second
    // window beside itself, sticking out, as a browser's profile menu does. What the capture
    // says of each is in the log ("capture:").
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let helper = Process()
    helper.executableURL = Bundle.main.executableURL
    // --tab: a second tab instead of something hung beside, chosen and then the first again.
    let tab = CommandLine.arguments.contains("--tab")
    // --goes: what hangs beside is taken away again after four seconds.
    let goes = CommandLine.arguments.contains("--goes")
    helper.arguments = ["--click-target", NSTemporaryDirectory() + "spatiand-clicks.txt", tab ? "--with-tab" : "--with-child"] + (goes ? ["--child-goes"] : [])
    try? helper.run()
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        after(1.5) { sp_control(3, true); after(0.1) { sp_control(3, false) } }
        after(3) { Task { if let info = await MacWindows.list().first(where: { $0.title == PointerTest.title }) { RoomWindows.shared.bring(info) } else { print("child: FAILED, no target window") } } }
        after(14) { sp_screenshot() }
        after(tab || goes ? 22 : 17) { helper.terminate(); Room.shared.stop(); exit(0) }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-beside") {
    // --selftest-beside [--host] [--quiet] [--hold seconds]: the room in a window and the click
    // target in it, which hangs one thing after another beside itself and takes each away
    // again (`PointerTest.beside`: bubbles past its right and bottom, its left and its top
    // edges, a card as a tooltip is, and -- not with --quiet -- a real menu). A picture of the
    // room is saved at each (SPATIAND_SCREENSHOTS), named in the log as it is taken, with where
    // the target is on this Mac; what the capture and the room make of each is in the log
    // ("capture:", "remote window"). The window in the room is to stay the size it is and
    // where it is throughout.
    //
    // With --host the window comes the long way: this Mac's host (a port, an identity and a
    // trusted list of its own: SPATIAND_HOST_PORT, SPATIAND_HOST_DIR) serves it to the room as
    // it serves a Deck, over the loopback.
    setenv("SPATIAND_HMD", "null", 1)
    let scratch = ProcessInfo.processInfo.environment["SPATIAND_TEST_DIR"] ?? NSTemporaryDirectory() + "spatiand-beside"
    setenv("XDG_CONFIG_HOME", scratch + "/config", 1)
    setenv("SPATIAND_SCREENSHOTS", scratch + "/pictures", 0)
    try? FileManager.default.createDirectory(atPath: scratch + "/config/spatiand", withIntermediateDirectories: true)
    try? FileManager.default.createDirectory(atPath: scratch + "/pictures", withIntermediateDirectories: true)
    let hosted = CommandLine.arguments.contains("--host")
    let quiet = CommandLine.arguments.contains("--quiet")
    let hold = CommandLine.arguments.firstIndex(of: "--hold").flatMap { CommandLine.arguments.dropFirst($0 + 1).first }.flatMap { Double($0) } ?? 5
    let file = scratch + "/clicks.txt"
    let arguments = ["--click-target", file, "--beside", "--beside-at", "14", "--beside-hold", "\(hold)"] + (quiet ? ["--quiet"] : [])
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    var helperApp: NSRunningApplication?
    // The target is an application of its own -- this program under another name, in a bundle
    // made beside the test's files -- and the room and the host are shown that application's
    // windows and no others (`SPATIAND_TEST_ONLY_BUNDLE`): nothing of anyone's own is brought
    // into a test's room, or into its pictures.
    let bundleID = "com.example.spatiand-beside-test"
    setenv("SPATIAND_TEST_ONLY_BUNDLE", bundleID, 1)
    let app = scratch + "/Spatiand Beside Test.app"
    try? FileManager.default.removeItem(atPath: app)
    try? FileManager.default.createDirectory(atPath: app + "/Contents/MacOS", withIntermediateDirectories: true)
    try? FileManager.default.copyItem(atPath: Bundle.main.executablePath ?? "", toPath: app + "/Contents/MacOS/BesideTest")
    try? FileManager.default.createSymbolicLink(atPath: app + "/Contents/Frameworks", withDestinationPath: Bundle.main.bundlePath + "/Contents/Frameworks")
    let plist: [String: Any] = ["CFBundleIdentifier": bundleID, "CFBundleExecutable": "BesideTest", "CFBundleName": "Spatiand Beside Test", "CFBundlePackageType": "APPL"]
    (plist as NSDictionary).write(toFile: app + "/Contents/Info.plist", atomically: true)
    if hosted {
        // The room has the window from the host alone, not also as one of this Mac's own.
        setenv("SPATIAND_TEST_NO_MAC_WINDOWS", "1", 1)
        setenv("SPATIAND_HOST_TRUST_SELF", "1", 1)
        setenv("SPATIAND_HOST_PORT", "47655", 0)
        setenv("SPATIAND_HOST_DIR", scratch + "/host/identity", 0)
        try? FileManager.default.createDirectory(atPath: scratch + "/host", withIntermediateDirectories: true)
        let host = MacHost.shared
        host.start()
        guard let link = host.link else { print("beside: FAILED, the host could not start"); exit(1) }
        // The room's own identity, made now so that the host can be told to trust it.
        if let room = Link(identityDir: scratch + "/config/spatiand") { link.trust(room.fingerprint); print("beside: the host \(link.fingerprint.prefix(8)) trusts the room \(room.fingerprint.prefix(8))") }
        try? "[[remote]]\nhost = \"127.0.0.1:\(MacHost.port)\"\nfingerprint = \"\(link.fingerprint)\"\nlaunch = [\"\(bundleID)\"]\n".write(toFile: scratch + "/config/spatiand/prefs.toml", atomically: true, encoding: .utf8)
    } else {
        try? FileManager.default.removeItem(atPath: scratch + "/config/spatiand/prefs.toml")
    }
    let configuration = NSWorkspace.OpenConfiguration()
    configuration.arguments = arguments
    configuration.activates = !quiet
    configuration.createsNewApplicationInstance = true
    NSWorkspace.shared.openApplication(at: URL(fileURLWithPath: app), configuration: configuration) { running, error in
        helperApp = running
        print("beside: the target application \(running.map { "is \($0.bundleIdentifier ?? "?"), pid \($0.processIdentifier)" } ?? "did not start: \(String(describing: error))")")
    }
    let began = Date()
    func shot(_ at: Double, _ what: String) {
        after(at) {
            Task {
                let info = await MacWindows.list().first(where: { $0.title == PointerTest.title })
                let frame = info.flatMap { MacWindows.currentFrame($0) } ?? info?.frame
                print(String(format: "beside: picture %.1f s, %@; the target on this Mac is %@", Date().timeIntervalSince(began), what, frame.map { String(format: "%.0fx%.0f at %.0f,%.0f", $0.width, $0.height, $0.minX, $0.minY) } ?? "not found"))
                sp_screenshot()
            }
        }
    }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        after(1.5) { sp_control(3, true); after(0.1) { sp_control(3, false) } }
        if !hosted {
            after(3) { Task { if let info = await MacWindows.list().first(where: { $0.title == PointerTest.title }) { RoomWindows.shared.bring(info) } else { print("beside: FAILED, no target window") } } }
        }
        // The target opened about when this did, and its first thing comes 14 seconds after.
        let step = hold + 1
        shot(11, "the window alone")
        for (n, name) in ["a bubble past its right and bottom edges", "a bubble past its left edge", "a bubble past its top edge", "a card as a tooltip is, past its bottom edge"].enumerated() {
            shot(14.5 + step * Double(n) + hold * 0.6, name)
            shot(14.5 + step * Double(n) + hold + 0.75, "the window alone again, after " + name)
        }
        if !quiet {
            shot(14.5 + step * 4 + hold * 0.6, "a real menu past its right and bottom edges")
            shot(14.5 + step * 5 + 2.5, "the window alone again, after the menu")
        }
        after(14.5 + step * (quiet ? 4 : 5) + 5) {
            print("beside: stages, as the target wrote them:\n" + ((try? String(contentsOfFile: file + ".stages", encoding: .utf8)) ?? "none"))
            helperApp?.terminate()
            Room.shared.stop()
            after(0.5) { exit(0) }
        }
    }
    application.run()
}

if let at = CommandLine.arguments.firstIndex(of: "--picture-settings") {
    // --picture-settings <file>: the settings window, on the page SPATIAND_SETTINGS_PAGE says,
    // drawn into a PNG. For looking at it without sitting at the Mac.
    let file = CommandLine.arguments.dropFirst(at + 1).first ?? NSTemporaryDirectory() + "settings.png"
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    let settings = SettingsWindow(hotkeyStatus: { "Both chords are active." })
    DispatchQueue.main.async {
        settings.show()
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
            if let image = CGWindowListCreateImage(.null, .optionIncludingWindow, CGWindowID(settings.number), [.boundsIgnoreFraming, .bestResolution]) {
                let rep = NSBitmapImageRep(cgImage: image)
                try? rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: file))
            }
            exit(0)
        }
    }
    application.run()
}

if let at = CommandLine.arguments.firstIndex(of: "--selftest-hover") {
    // --selftest-hover <application> <part of a title> [--raise]: the room in a window, that
    // window brought into it, a screenshot, the pointer moved about over it as the room does
    // it, and another. With --raise the window is first brought to the top of the Mac's screen.
    let rest = Array(CommandLine.arguments.dropFirst(at + 1))
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        after(1.5) { sp_control(3, true); after(0.1) { sp_control(3, false) } }
        after(3) {
            Task {
                guard let info = await MacWindows.list().first(where: { $0.app == rest.first && $0.title.contains(rest.dropFirst().first ?? "") }) else { print("hover: FAILED, no such window"); return }
                RoomWindows.shared.bring(info)
                DispatchQueue.main.async {
                    if rest.contains("--raise") {
                        after(1) { if let ax = MacWindows.axWindow(info) { AXUIElementPerformAction(ax, kAXRaiseAction as CFString) }; NSRunningApplication(processIdentifier: info.pid)?.activate(options: []) }
                    }
                    after(5) { print("hover: before"); sp_screenshot() }
                    for i in 0..<40 {
                        after(6 + Double(i) * 0.05) {
                            let p = CGPoint(x: info.frame.minX + info.frame.width * (0.3 + 0.01 * Double(i)), y: info.frame.minY + info.frame.height * (0.3 + 0.01 * Double(i)))
                            let event = CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left)
                            event?.setIntegerValueField(.eventSourceUserData, value: spatiandEventMark)
                            event?.postToPid(info.pid)
                        }
                    }
                    after(8.5) { print("hover: moved about"); sp_screenshot() }
                    after(12) { print("hover: and a while after"); sp_screenshot() }
                }
            }
        }
        after(16) { Room.shared.stop(); exit(0) }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-terminal-tabs") {
    // The room in a window, Terminal's front window brought into it, and then Command-T, and
    // the first tab chosen again, as keys to Terminal. What is found of each window is in the log.
    setenv("SPATIAND_HMD", "null", 1)
    setenv("SPATIAND_DEBUG_TABS", "1", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    func key(_ code: CGKeyCode, _ flags: CGEventFlags) {
        for down in [true, false] {
            let e = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down)
            e?.flags = flags
            e?.setIntegerValueField(.eventSourceUserData, value: spatiandEventMark)
            e?.post(tap: .cghidEventTap)
            usleep(30_000)
        }
    }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        after(3) {
            Task {
                guard let info = await MacWindows.list().first(where: { $0.app == "Terminal" && $0.title.hasPrefix(CommandLine.arguments.last ?? "") }) else { print("tabs: FAILED, no test window of Terminal's") ; return }
                RoomWindows.shared.bring(info)
                DispatchQueue.main.async {
                    after(4) { NSRunningApplication(processIdentifier: info.pid)?.activate(options: []); if let ax = MacWindows.axWindow(info) { AXUIElementPerformAction(ax, kAXRaiseAction as CFString) } }
                    after(10) { print("tabs: the tab before"); key(0x21, [.maskCommand, .maskShift]) }
                    after(16) { print("tabs: the tab after"); key(0x1E, [.maskCommand, .maskShift]) }
                }
            }
        }
        after(24) { Room.shared.stop(); exit(0) }
    }
    application.run()
}

if let at = CommandLine.arguments.firstIndex(of: "--selftest-menu") {
    // --selftest-menu <application>: the room in a window, that application's first window
    // brought into it, its menu button pressed, the third menu opened, and backed out of.
    // Three screenshots: the bar's menus, what is in the third, and the window after.
    let name = CommandLine.arguments.dropFirst(at + 1).first ?? ""
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    func after(_ seconds: Double, _ body: @escaping () -> Void) { DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: body) }
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        after(1.5) { sp_control(3, true); after(0.1) { sp_control(3, false) } }
        after(3) {
            Task {
                guard let info = await MacWindows.list().first(where: { $0.app == name }) else { print("menu: FAILED, no window of \(name)"); return }
                RoomWindows.shared.bring(info)
                DispatchQueue.main.async {
                    after(4) {
                        guard let shown = RoomWindows.shared.shownWindow(bundle: info.bundle) else { print("menu: FAILED, the window is not on show"); return }
                        RoomWindows.shared.menu(of: shown.id)
                    }
                    after(6) { sp_screenshot() }
                    after(7) { RoomWindows.shared.menuChosen(2) }
                    after(9) { sp_screenshot() }
                    after(10) { RoomWindows.shared.menuBack() }
                    after(11) { RoomWindows.shared.menuBack() }
                    after(13) { sp_screenshot() }
                }
            }
        }
        after(22) { Room.shared.stop(); exit(0) }
    }
    application.run()
}

if let at = CommandLine.arguments.firstIndex(of: "--selftest-app-sound") {
    // --selftest-app-sound <application>: the room in a window, that application's first window
    // brought into it, and twenty seconds of whatever it is playing taken for the room. What
    // the tap and the sound engine say is in the log.
    let name = CommandLine.arguments.dropFirst(at + 1).first ?? ""
    setenv("SPATIAND_HMD", "null", 1)
    setenv("SPATIAND_DEBUG_TAP", "1", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        DispatchQueue.main.asyncAfter(deadline: .now() + 3) {
            Task { if let info = await MacWindows.list().first(where: { $0.app == name }) { RoomWindows.shared.bring(info) } else { print("app sound: FAILED, no window of \(name)") } }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 24) { Room.shared.stop(); exit(0) }
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-record") {
    // The room in a window, recorded for five seconds by the room's own recorder, as the
    // settings' Record row does: the log says where the file is (~/Movies/Spatiand, or
    // SPATIAND_RECORDINGS) and how long.
    setenv("SPATIAND_HMD", "null", 1)
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    DispatchQueue.main.async {
        Room.shared.start(preview: true)
        DispatchQueue.main.asyncAfter(deadline: .now() + 3) { sp_record() }
        DispatchQueue.main.asyncAfter(deadline: .now() + 8) { sp_record() }
        DispatchQueue.main.asyncAfter(deadline: .now() + 12) { Room.shared.stop(); exit(0) }
    }
    application.run()
}


if let at = CommandLine.arguments.firstIndex(of: "--selftest-desk") {
    // --selftest-desk <application> [folder]: one of Spatiand's own applications in 2D mode, as
    // a window on this Mac; an address typed (Command-L), the window resized, scrolled, then
    // closed by its close button, each step through the calls the window's own events make.
    // The window as the window server shows it is saved after each step (folder, else
    // ~/screenshots). Does not touch the running Spatiand, nor its settings.
    setenv("XDG_CONFIG_HOME", NSTemporaryDirectory() + "spatiand-preview", 0)
    let args = Array(CommandLine.arguments[(at + 1)...])
    // SpatiQuill unless named: SpatiMesh's steps below are for its window, which the Mac has none of
    // until its Chromium port (the Rust window program was removed on 2026-11-10).
    let name = args.first ?? "SpatiQuill"
    let folder = args.count > 1 ? args[1] : NSHomeDirectory() + "/screenshots"
    try? FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    // Mac key codes of the keys that type these, on a US layout.
    let keys: [Character: UInt16] = Dictionary(uniqueKeysWithValues: zip(
        "asdfhgzxcv bqweryt123465=97-80]ou[ip lj'k;\\,/nm.", 
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47].map { UInt16($0) }
    ).filter { $0.0 != " " }).merging([" ": 49]) { a, _ in a }
    func shoot(_ step: String) {
        guard let window = DeskWindows.shared.all.first else { print("desk: \(step): no window"); return }
        let size = window.contentRect(forFrameRect: window.frame).size
        print("desk: \(step): \"\(window.title)\" \(Int(size.width))x\(Int(size.height))")
        guard let image = CGWindowListCreateImage(.null, .optionIncludingWindow, CGWindowID(window.windowNumber), [.boundsIgnoreFraming]) else { print("desk: \(step): no picture (Screen Recording?)"); return }
        let rep = NSBitmapImageRep(cgImage: image)
        try? rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: "\(folder)/desk-\(step).png"))
    }
    func id() -> UInt32? { (DeskWindows.shared.all.first?.contentView as? DeskView)?.id }
    func press(_ code: UInt16) { if let id = id() { sp_desk_key(id, code, true); sp_desk_key(id, code, false) } }
    func type(_ text: String) { for c in text { if let code = keys[c] { press(code) } } }
    var t = 0.0
    func then(_ wait: Double, _ step: @escaping () -> Void) { t += wait; DispatchQueue.main.asyncAfter(deadline: .now() + t, execute: step) }
    then(0.5) { Room.shared.openOwn(name) }
    then(8) { shoot("opened") }
    if name == "SpatiMesh", args.count > 2 {
        // --selftest-desk SpatiMesh <folder> <address>: the address opened and its page clicked,
        // for its sound; then closed. With SPATIAND_DEBUG_OWN_SOUND, the session says how loud
        // what reaches it is.
        then(0.5) {
            guard let id = id() else { return }
            sp_desk_key(id, 0x37, true); press(0x25); sp_desk_key(id, 0x37, false)
            for c in args[2] {
                if c == ":" { sp_desk_key(id, 0x38, true); press(0x29); sp_desk_key(id, 0x38, false) } else if let code = keys[c] { press(code) }
            }
            press(0x24)
        }
        then(6) { if let id = id() { sp_desk_motion(id, 500, 500); sp_desk_button(id, 0x110, true); sp_desk_button(id, 0x110, false) } }
        then(12) { shoot("sound") }
        then(0.5) { DeskWindows.shared.all.first?.performClose(nil) }
        then(4) { Room.shared.stop(); exit(0) }
        application.run()
    }
    if name != "SpatiMesh" {
        // The others: shown, resized, closed.
        then(0.5) { DeskWindows.shared.all.first?.setContentSize(NSSize(width: 1000, height: 700)) }
        then(3) { shoot("resized") }
        then(0.5) { DeskWindows.shared.all.first?.performClose(nil) }
        then(4) {
            print("desk: after the close button: \(DeskWindows.shared.all.count) window(s) left")
            Room.shared.stop()
            exit(0)
        }
        application.run()
    }
    then(0.5) {
        guard let id = id() else { return }
        sp_desk_focus(id, true)
        sp_desk_key(id, 0x37, true); press(0x25); sp_desk_key(id, 0x37, false)
        type("en.wikipedia.org"); press(0x24)
    }
    then(10) { shoot("typed") }
    then(0.5) { DeskWindows.shared.all.first?.setContentSize(NSSize(width: 1100, height: 760)) }
    then(4) { shoot("resized") }
    then(0.5) { if let id = id() { sp_desk_motion(id, 500, 400); sp_desk_scroll(id, 0, 600, false) } }
    then(3) { shoot("scrolled") }
    // Through AppKit itself now, as the window's own events: a click on SpatiMesh's own address
    // bar (where it is does not depend on a web page), and a search typed and sent.
    then(0.5) { if let id = id() { sp_desk_scroll(id, 0, -2000, false) } }
    func post(_ event: NSEvent?) { if let event { NSApp.postEvent(event, atStart: false) } }
    func click(_ x: CGFloat, _ yFromTop: CGFloat) {
        guard let window = DeskWindows.shared.all.first else { return }
        let height = window.contentRect(forFrameRect: window.frame).height
        let at = NSPoint(x: x, y: height - yFromTop)
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            post(NSEvent.mouseEvent(with: type, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                    windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: type == .leftMouseDown ? 1 : 0))
        }
    }
    func key(_ code: UInt16, _ text: String) {
        guard let window = DeskWindows.shared.all.first else { return }
        for type in [NSEvent.EventType.keyDown, .keyUp] {
            post(NSEvent.keyEvent(with: type, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                  windowNumber: window.windowNumber, context: nil, characters: text, charactersIgnoringModifiers: text, isARepeat: false, keyCode: code))
        }
    }
    then(2) { DeskWindows.shared.all.first?.makeKeyAndOrderFront(nil); click(500, 93) }
    then(2) { shoot("clicked") }
    then(0.5) { for c in "hrtf wikipedia" { if let code = keys[c] { key(code, String(c)) } }; key(0x24, "\r") }
    then(8) { shoot("searched") }
    // The clipboard, both ways, through the session's and the Mac's (a pasteboard of the test's
    // own, SPATIAND_PASTEBOARD): pasted into the bar, the address copied out, a page's text
    // copied out.
    let board = ProcessInfo.processInfo.environment["SPATIAND_PASTEBOARD"].map { NSPasteboard(name: .init($0)) }
    func command(_ code: UInt16) { if let id = id() { sp_desk_key(id, 0x37, true); press(code); sp_desk_key(id, 0x37, false) } }
    then(0.5) {
        guard let board else { print("desk: clipboard: not tested (no SPATIAND_PASTEBOARD)"); return }
        board.clearContents()
        board.setString("spatiandpastetest", forType: .string)
    }
    then(2) { command(0x25); command(0x09); press(0x24) }
    then(8) { shoot("pasted") }
    // Waits for the pasteboard to change from `before`, and says what came and how long it took.
    func watch(_ what: String, _ before: String?, _ started: Date = Date()) {
        let now = board?.string(forType: .string)
        if now != before || Date().timeIntervalSince(started) > 5 {
            let took = Int(Date().timeIntervalSince(started) * 1000)
            print("desk: clipboard after copying the \(what): \((now ?? "nothing").prefix(60).replacingOccurrences(of: "\n", with: " ")) (\(now != before ? "\(took) ms" : "no change in 5 s"))")
            return
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { watch(what, before, started) }
    }
    then(0.5) { command(0x25); type("example.com"); press(0x24) }
    then(6) { let before = board?.string(forType: .string); command(0x25); command(0x08); watch("address", before) }
    then(6) { press(0x35) }
    then(0.5) {
        guard let id = id() else { return }
        sp_desk_motion(id, 300, 400); sp_desk_button(id, 0x110, true); sp_desk_button(id, 0x110, false)
    }
    then(1) { let before = board?.string(forType: .string); command(0x00); command(0x08); watch("page", before) }
    // Pasted into a page: DuckDuckGo's search box has the focus when it opens.
    then(6) { board?.clearContents(); board?.setString("spatiandpagepaste", forType: .string); command(0x25); type("duckduckgo.com"); press(0x24) }
    then(8) { command(0x09); press(0x24) }
    then(8) { shoot("page-pasted") }
    then(0.5) { DeskWindows.shared.all.first?.performClose(nil) }
    then(4) {
        print("desk: after the close button: \(DeskWindows.shared.all.count) window(s) left")
        Room.shared.stop()
        exit(0)
    }
    application.run()
}

if CommandLine.arguments.contains("--selftest-local") {
    exit(LocalTests.run())
}

if CommandLine.arguments.contains("--selftest-curtain") {
    // --selftest-curtain [--every]: the black over this Mac's own screens while a device uses it, up for
    // two seconds with nothing woken or put to sleep (`CurtainTest`).
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    DispatchQueue.main.async { CurtainTest.run(every: CommandLine.arguments.contains("--every")) }
    application.run()
}

if CommandLine.arguments.contains("--selftest-host-mic") {
    // The buddy's microphone as a device of this Mac's, with no session: a tone is played into
    // it as a session's voice is, and what an application would record from it is measured
    // (`HostMicrophone.selfTest`). The device has to be on this Mac first (Spatiand's settings).
    exit(HostMicrophone.selfTest() ? 0 : 1)
}

if CommandLine.arguments.contains("--selftest-host-pad") {
    // The controller this Mac makes for a device that is using it: whether macOS lets it be
    // made, and, made, a button pressed and a stick pushed for a few seconds for a program that
    // lists controllers to see.
    HostPad.shared.start()
    guard HostPad.shared.exists else { print("host pad: \(HostPad.shared.state)"); exit(1) }
    print("host pad: made; pressing A and pushing the left stick right for five seconds")
    HostPad.shared.apply(["buttons": 1, "dpad": 0, "left": [1.0, 0.0], "right": [0.0, 0.0], "triggers": [0.0, 0.0], "extra": [0.0, 0.0, 0.0, 0.0]])
    Thread.sleep(forTimeInterval: 5)
    HostPad.shared.stop()
    exit(0)
}

if let at = CommandLine.arguments.firstIndex(of: "--serve-host") {
    // --serve-host <seconds>: this Mac as a host and nothing else, for another program to connect to.
    let seconds = Double(CommandLine.arguments.dropFirst(at + 1).first ?? "") ?? 60
    // **A test host with an identity of its own (`SPATIAND_HOST_DIR`) keeps settings of its own
    // too**, beside that identity, unless told where (`SPATIAND_APPS_CONFIG`). It used to share
    // this Mac's real ones, and a test session that connected to it exchanged settings with
    // them: on 2026-11-18 a scratch room's list of devices, newer than the owner's, went into
    // this Mac's and from there to his other machines (two made-up devices, taken off again
    // with --forget-device; the list's key changed twice, as it does at any removal).
    if let dir = ProcessInfo.processInfo.environment["SPATIAND_HOST_DIR"], ProcessInfo.processInfo.environment["SPATIAND_APPS_CONFIG"] == nil {
        setenv("SPATIAND_APPS_CONFIG", dir + "/settings", 1)
    }
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    DispatchQueue.main.async {
        MacHost.shared.start()
        MacHost.shared.openPairing()
        // `SPATIAND_HOST_TEST_LOCKED=<seconds>`: as though this Mac were locked from the start
        // and unlocked after that long, for looking at what a session shows meanwhile and
        // after without locking the Mac (which only a person at it can undo).
        if let seconds = ProcessInfo.processInfo.environment["SPATIAND_HOST_TEST_LOCKED"].flatMap(Double.init) {
            MacHost.shared.macLocked = true
            DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { MacHost.shared.macLocked = false }
        }
        // `SPATIAND_HOST_TEST_NOTICE=<seconds>,<words>`: as though a banner with those words had
        // come up after that long (a `|` in them parts its two lines), for looking at what a
        // session shows of it where macOS shows no banner (see `Notices`).
        if let test = ProcessInfo.processInfo.environment["SPATIAND_HOST_TEST_NOTICE"], let comma = test.firstIndex(of: ","),
           let seconds = Double(test[..<comma]) {
            let words = test[test.index(after: comma)...].replacingOccurrences(of: "|", with: "\n")
            DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { Notices.shared.onShown?(words) }
            DispatchQueue.main.asyncAfter(deadline: .now() + seconds + 8) { Notices.shared.onShown?("") }
        }
        print("serving as \(MacHost.shared.address), fingerprint \(MacHost.shared.link?.fingerprint ?? "?")")
        // Its time up, it ends as the app does: a session connected is told the host is stopping.
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { MacHost.shared.stop(); exit(0) }
    }
    application.run()
}

if let at = CommandLine.arguments.firstIndex(of: "--selftest-host") {
    let args = Array(CommandLine.arguments[(at + 1)...])
    let application = NSApplication.shared
    application.setActivationPolicy(.accessory)
    DispatchQueue.main.async { HostTest.run(bundle: args.first ?? "com.apple.Terminal") }
    application.run()
}



let application = NSApplication.shared
let delegate = App()
application.delegate = delegate
// A menu-bar app: no Dock icon and no main window.
application.setActivationPolicy(.accessory)
application.run()

/// A lock only one running Spatiand holds, let go of by the system when the process ends.
enum OnlyOne {
    private static var held: Int32 = -1

    /// Whether this process is the one. Waits a moment, for a predecessor that is on its way out.
    static func take() -> Bool {
        let path = NSTemporaryDirectory() + "spatiand.lock"
        // Close-on-exec: every program Spatiand starts would otherwise inherit the lock, and
        // one that outlives Spatiand (the storage service does, by design) would hold it, so
        // that no Spatiand could start again until it was killed.
        let fd = open(path, O_CREAT | O_RDWR | O_CLOEXEC, 0o600)
        guard fd >= 0 else { return true }
        for _ in 0..<20 {
            if flock(fd, LOCK_EX | LOCK_NB) == 0 { held = fd; return true }
            usleep(100_000)
        }
        close(fd)
        return false
    }
}
