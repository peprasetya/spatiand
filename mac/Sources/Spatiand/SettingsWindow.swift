//  SettingsWindow.swift — what the owner can change, opened by Ctrl-Tab or from the menu.

import AppKit
import ServiceManagement
import SwiftUI

/// What the settings keep only while they are open. Not SwiftUI's `@State`: in the macOS 27 SDK
/// that is a macro whose plugin comes with Xcode alone, and the app is to build with just the
/// Command Line Tools too (an M6 Mac mini without Xcode, 2026-11-09).
final class SettingsLocal: ObservableObject {
    @Published var atLogin = SMAppService.mainApp.status == .enabled
    @Published var loginProblem = ""
    /// The switch is being put back to how it stands, by no hand: nothing is asked of macOS for that.
    var loginPutBack = false
    /// Which page is open; a test may say which to begin on.
    @Published var page = Int(ProcessInfo.processInfo.environment["SPATIAND_SETTINGS_PAGE"] ?? "") ?? 0
    /// How things stand with the driver of the buddy's microphone (`HostMicrophone`), what
    /// went wrong the last time it was put on or taken off, and whether that is under way.
    @Published var microphone = HostMicrophone.shared.presence
    @Published var microphoneProblem = ""
    @Published var microphoneBusy = false

    /// The same of the driver of the Mac's silent output (`HostSpeakers`).
    @Published var speakers = HostSpeakers.shared.presence
    @Published var speakersProblem = ""
    @Published var speakersBusy = false

    /// What this Mac opens links with (`MacLinks`), what went wrong the last time it was changed, and
    /// whether that is under way.
    @Published var links = MacLinks.standing()
    @Published var linksProblem = ""
    @Published var linksBusy = false

    /// Make Spatiand this Mac's browser, or give links back: macOS asks the owner to confirm it.
    func changeLinks(toSpatiand: Bool) {
        guard !linksBusy else { return }
        linksBusy = true
        linksProblem = ""
        MacLinks.change(toSpatiand: toSpatiand) { [weak self] problem in
            self?.linksBusy = false
            self?.linksProblem = problem ?? ""
            self?.links = MacLinks.standing()
        }
    }

    /// Put the microphone's driver on this Mac, or take it off: macOS asks for the password.
    func changeMicrophone(install: Bool) {
        guard !microphoneBusy else { return }
        microphoneBusy = true
        microphoneProblem = ""
        let done: (String?) -> Void = { [weak self] problem in
            self?.microphoneBusy = false
            self?.microphoneProblem = problem ?? ""
            self?.microphone = HostMicrophone.shared.presence
            MacHost.shared.microphoneSettingChanged()
        }
        if install { HostMicrophone.shared.install(done: done) } else { HostMicrophone.shared.remove(done: done) }
    }

    /// Put the silent output's driver on this Mac, or take it off: macOS asks for the password.
    func changeSpeakers(install: Bool) {
        guard !speakersBusy else { return }
        speakersBusy = true
        speakersProblem = ""
        let done: (String?) -> Void = { [weak self] problem in
            self?.speakersBusy = false
            self?.speakersProblem = problem ?? ""
            self?.speakers = HostSpeakers.shared.presence
            HostSpeakers.shared.settingChanged()
        }
        if install { HostSpeakers.shared.install(done: done) } else { HostSpeakers.shared.remove(done: done) }
    }
}

struct SettingsView: View {
    @AppStorage("presentation", store: Defaults.store) private var presentation = Presentation.automatic.rawValue
    @AppStorage("audioOutputUID", store: Defaults.store) private var output = ""
    @AppStorage("commandIsControl", store: Defaults.store) private var commandIsControl = true
    @AppStorage("maxKbit", store: Defaults.store) private var maxKbit = 10_000
    @AppStorage("glassesStereo", store: Defaults.store) private var glassesStereo = true
    @AppStorage("captureInput", store: Defaults.store) private var captureInput = true
    @AppStorage("hostControlIsCommand", store: Defaults.store) private var hostControlIsCommand = true
    @AppStorage("hotkeys", store: Defaults.store) private var hotkeys = true
    @AppStorage("gamepads", store: Defaults.store) private var gamepads = true
    @AppStorage("notifications", store: Defaults.store) private var notifications = true
    @AppStorage("mirroringReminderDeclined", store: Defaults.store) private var mirroringReminderDeclined = false
    @AppStorage("soundPlacement", store: Defaults.store) private var soundPlacement = true
    @AppStorage("deepClickTwoFingers", store: Defaults.store) private var deepClickTwoFingers = false
    @AppStorage("deepClickTwoFingersPressure", store: Defaults.store) private var deepClickTwoFingersPressure = 0.6
    @StateObject private var local = SettingsLocal()
    let hotkeyStatus: () -> String
    let hotkeysChanged: () -> Void

    @AppStorage("hostEnabled", store: Defaults.store) private var hostEnabled = false
    @AppStorage("hostMaxKbit", store: Defaults.store) private var hostMaxKbit = 25_000
    @AppStorage("hostMaxFps", store: Defaults.store) private var hostMaxFps = 72
    @AppStorage("hostPort", store: Defaults.store) private var hostPort = 47600
    @AppStorage("hostMicrophone", store: Defaults.store) private var hostMicrophone = true
    @AppStorage("hostGamepad", store: Defaults.store) private var hostGamepad = true
    @AppStorage("hostSoundOnDeviceOnly", store: Defaults.store) private var hostSoundOnDeviceOnly = false
    @AppStorage("hostDarkScreens", store: Defaults.store) private var hostDarkScreens = true
    @AppStorage("virtualScreen", store: Defaults.store) private var virtualScreen = "1920x1080"

    /// The small print under a setting: wrapped, never cut off.
    private func note(_ text: String, colour: Color = .secondary) -> some View {
        Text(text).font(.callout).foregroundColor(colour).fixedSize(horizontal: false, vertical: true)
    }

    var body: some View {
        TabView(selection: $local.page) {
            glasses.tabItem { Label("Glasses", systemImage: "eyeglasses") }.tag(0)
            control.tabItem { Label("Control", systemImage: "cursorarrow.rays") }.tag(1)
            sound.tabItem { Label("Sound", systemImage: "speaker.wave.2") }.tag(2)
            computers.tabItem { Label("Computers", systemImage: "desktopcomputer") }.tag(3)
            general.tabItem { Label("General", systemImage: "gearshape") }.tag(4)
        }
        .frame(width: 600, height: 470)
    }

    private var glasses: some View {
        Form {
            Section {
                Picker("Show windows", selection: $presentation) {
                    ForEach(Presentation.allCases, id: \.rawValue) { Text($0.title).tag($0.rawValue) }
                }
                // (Heard as the glasses coming or going is: the windows go where they now belong.)
                .onChange(of: presentation) { _ in Room.shared.onChange?() }
                Toggle("Show the glasses in 3D", isOn: $glassesStereo)
                note("Applies the next time the glasses are plugged in.")
            }
            Section {
                Toggle("Show this Mac\u{2019}s notifications under the clock", isOn: $notifications)
                    .onChange(of: notifications) { _ in Notices.shared.settingChanged() }
                note("In the room, and on a device this Mac\u{2019}s windows are used from. macOS shows no banner while a screen is mirrored or shared, which Spatiand\u{2019}s virtual screen and the windows it shows elsewhere count as: turn on System Settings \u{203A} Notifications \u{203A} \u{201C}Allow notifications when mirroring or sharing the display\u{201D}, or they are heard and not seen.")
                Toggle("Remind me about this", isOn: Binding(get: { !mirroringReminderDeclined }, set: { mirroringReminderDeclined = !$0 }))
            }
            Section("Virtual screen") {
                Picker("Size", selection: $virtualScreen) {
                    ForEach(MacScreens.sizes, id: \.name) { Text($0.name).tag("\($0.width)x\($0.height)") }
                }
                .onChange(of: virtualScreen) { _ in MacScreens.applyChoice() }
                note("A screen of its own for this Mac, shown only in the glasses or on a device using this Mac: bring it out from the list of windows, under Screens. macOS takes it for a monitor, so windows can be put on it and it is arranged in System Settings \u{2192} Displays. It offers these sizes as a monitor does: choose one here or in System Settings \u{2192} Displays, while it is in use, and it is kept.")
            }
        }
        .formStyle(.grouped)
    }

    private var control: some View {
        Form {
            Section("Mouse and keyboard") {
                Toggle("Steer the glasses with this Mac\u{2019}s mouse and keyboard", isOn: $captureInput)
                note("Control-Option-G gives them back to the Mac\u{2019}s own screen, and takes them again.")
            }
            Section("Trackpad, in the glasses") {
                LabeledContent("Two fingers", value: "Scroll")
                LabeledContent("Pinch on a title bar", value: "Nearer or further")
                LabeledContent("Three fingers", value: "Drag, as a held button")
                LabeledContent("Four fingers up / down", value: "Launcher / back")
                LabeledContent("Four-finger tap", value: "Recentre")
                note("A click and a deep click with one to five fingers can each be given an action of its own -- a keyboard shortcut, a mouse button, closing the window -- for each application: in the glasses, Settings \u{2192} Controller layout \u{2192} Trackpad clicks. Unassigned, a click does what it always did.")
                Toggle("Deep click with two fingers (the pad taps to confirm)", isOn: $deepClickTwoFingers)
                if deepClickTwoFingers {
                    Slider(value: $deepClickTwoFingersPressure, in: 0.3...0.95, step: 0.05) {
                        Text("How hard")
                    } minimumValueLabel: { Text("Lighter") } maximumValueLabel: { Text("Harder") }
                    note("macOS gives two fingers no deep click of its own, so it is read from how hard they press. An ordinary click is well below the lightest.")
                }
                let system = SystemGestures.enabled()
                if !system.isEmpty {
                    note("macOS is also using these on the trackpad: " + system.joined(separator: "; ") + ". They happen on the Mac as well, so turn them off if they get in the way.", colour: .orange)
                    Button("Open Trackpad settings\u{2026}") {
                        if let url = URL(string: "x-apple.systempreferences:com.apple.Trackpad-Settings") { NSWorkspace.shared.open(url) }
                    }
                }
            }
            Section("Game controllers") {
                Toggle("Work as they do on the Deck", isOn: $gamepads)
                note("By cable or Bluetooth. A pad\u{2019}s touchpad moves the pointer and its press clicks; the PS button opens the menu. Layouts saved now are kept in ~/.config/spatiand/apps/layouts, which a paired Deck shares; to use an older one of a Deck\u{2019}s, copy it from its ~/.config/spatiand/layouts to the same place on this Mac.")
            }
        }
        .formStyle(.grouped)
    }

    private var sound: some View {
        Form {
            Section {
                Picker("Sound output", selection: $output) {
                    Text("Same as this Mac").tag("")
                    ForEach(AudioDevices.outputs(), id: \.uid) { Text($0.name).tag($0.uid) }
                }
                .onChange(of: output) { _ in AudioOut.shared.applyDevice(); Room.shared.applyOutput() }
            }
            Section {
                Toggle("A Mac application\u{2019}s sound comes from its window", isOn: $soundPlacement)
                note("In the glasses, its sound is taken from the Mac\u{2019}s speakers and placed where its window is. Applies the next time the glasses are plugged in; macOS asks once whether Spatiand may record system audio.")
            }
        }
        .formStyle(.grouped)
    }

    private var computers: some View {
        Form {
            Section("Other computers, used from this Mac") {
                Picker("Video limit", selection: $maxKbit) {
                    Text("4 Mbit/s (weak Wi-Fi)").tag(4_000)
                    Text("8 Mbit/s").tag(8_000)
                    Text("10 Mbit/s").tag(10_000)
                    Text("16 Mbit/s").tag(16_000)
                    Text("25 Mbit/s").tag(25_000)
                    Text("40 Mbit/s (wired)").tag(40_000)
                }
                .onChange(of: maxKbit) { _ in Model.shared.sendBandwidth() }
                Toggle("Command works as Control in their windows", isOn: $commandIsControl)
            }
            Section("This Mac, used from another device") {
                Toggle("Let a paired Deck or Beam Pro use this Mac\u{2019}s windows", isOn: $hostEnabled)
                    .onChange(of: hostEnabled) { on in if on { MacHost.shared.start() } else { MacHost.shared.stop() } }
                if hostEnabled { note("Reached as \(MacHost.shared.address). Pair a device from the Spatiand menu.") }
                Picker("Video limit", selection: $hostMaxKbit) {
                    Text("4 Mbit/s (weak Wi-Fi)").tag(4_000)
                    Text("8 Mbit/s").tag(8_000)
                    Text("10 Mbit/s").tag(10_000)
                    Text("16 Mbit/s").tag(16_000)
                    Text("25 Mbit/s").tag(25_000)
                    Text("40 Mbit/s (wired)").tag(40_000)
                }
                .onChange(of: hostMaxKbit) { _ in MacHost.shared.bandwidthChanged() }
                Picker("Most pictures a second", selection: $hostMaxFps) {
                    Text("30").tag(30)
                    Text("60").tag(60)
                    Text("72 (the glasses)").tag(72)
                    Text("90").tag(90)
                    Text("120").tag(120)
                }
                .onChange(of: hostMaxFps) { _ in MacHost.shared.rateChanged() }
                note("Never more than the device\u{2019}s display shows. A window that is not changing sends nothing at all, whatever these say.")
                TextField("Port", value: $hostPort, format: .number.grouping(.never))
                    .onSubmit { MacHost.shared.portChanged() }
                if (1024...65535).contains(hostPort) {
                    note("47600 unless another is needed. Press Return to use a new one: a device that is here is cut off, and each device has to be given the new address.")
                } else {
                    note("From 1024 to 65535; 47600 is used until it is.", colour: .orange)
                }
                Toggle("Its Control key works as Command here", isOn: $hostControlIsCommand)
            }
            Section("Played and spoken into from the device") {
                hostMicrophoneRows
                Toggle("Applications on this Mac see the buddy\u{2019}s game controller", isOn: $hostGamepad)
                    .onChange(of: hostGamepad) { _ in HostPad.shared.follow(hosting: MacHost.shared.running) }
                if hostGamepad { note(HostPad.shared.state, colour: HostPad.shared.refused ? .orange : .secondary) }
            }
            Section("This Mac\u{2019}s sound, while a device uses it") { hostSpeakersRows }
            Section("This Mac\u{2019}s screen, while a device uses it") {
                Toggle("Keep this Mac\u{2019}s screen dark while a device uses it", isOn: $hostDarkScreens)
                    .onChange(of: hostDarkScreens) { _ in MacHost.shared.darkScreensChanged() }
                note(hostDarkScreens
                    ? "When its screen has gone to sleep: macOS draws no window while it sleeps, so it is woken and covered in black, and sleeps again when the device leaves. Moving this Mac\u{2019}s own mouse, or pressing a key of its own, takes the black away. Its light stays on behind the black, and the pointer shows on it."
                    : "Its screen, once asleep, is woken by a press, a key or a scroll on the device, and shows what is done there.")
            }
            Section("Links pressed on this Mac") { linkRows }
        }
        .formStyle(.grouped)
        // (Looked at again each time the page is shown: it may have been put on or taken off since.)
        .onAppear {
            local.microphone = HostMicrophone.shared.presence
            local.speakers = HostSpeakers.shared.presence
            local.links = MacLinks.standing()
        }
    }

    /// Whether Spatiand is this Mac's browser, and the button that makes it so or gives links back.
    @ViewBuilder private var linkRows: some View {
        LabeledContent("Opened with", value: local.links.now)
        if local.links.ours {
            note("They open in SpatiMesh: in the glasses, in a window on this Mac without them, or on the device, for an application used from there. A link that has to stay on this Mac for that application opens with \(local.links.own).")
            Button("Give links back to \(local.links.own)\u{2026}") { local.changeLinks(toSpatiand: false) }.disabled(local.linksBusy)
        } else {
            note("Spatiand can be this Mac\u{2019}s browser: a link then opens in SpatiMesh, in the glasses, in a window on this Mac without them, or on the device, for an application used from there. macOS asks whether you want it. The browser there is now is kept, and can have links back here.")
            Button("Open links with Spatiand\u{2026}") { local.changeLinks(toSpatiand: true) }.disabled(local.linksBusy)
        }
        if !local.linksProblem.isEmpty { note(local.linksProblem, colour: .red) }
    }

    /// The buddy's microphone as a sound device of this Mac's: the setting, how things stand
    /// with its driver, and the button that puts it on or takes it off.
    @ViewBuilder private var hostMicrophoneRows: some View {
        Toggle("Applications on this Mac hear the buddy\u{2019}s microphone", isOn: $hostMicrophone)
            .onChange(of: hostMicrophone) { _ in MacHost.shared.microphoneSettingChanged() }
        switch local.microphone {
        case .ready:
            note("\u{201C}Headset Microphone (Spatiand)\u{201D} is one of this Mac\u{2019}s microphones, and the one it uses while a device is using this Mac; it has its usual one back when the device leaves. The buddy\u{2019}s microphone is opened only while an application here is recording.")
            Button("Take the microphone device off this Mac\u{2026}") { local.changeMicrophone(install: false) }.disabled(local.microphoneBusy)
        case .outOfDate:
            note("This Spatiand has a newer \u{201C}Headset Microphone (Spatiand)\u{201D} than the one on this Mac.", colour: .orange)
            Button("Update the microphone device\u{2026}") { local.changeMicrophone(install: true) }.disabled(local.microphoneBusy)
        case .installedNotLoaded:
            note("\u{201C}Headset Microphone (Spatiand)\u{201D} is on this Mac, and macOS has not taken it up yet: restart this Mac.", colour: .orange)
            Button("Take the microphone device off this Mac\u{2026}") { local.changeMicrophone(install: false) }.disabled(local.microphoneBusy)
        case .notInstalled:
            note("Needs a sound device of Spatiand\u{2019}s own on this Mac, \u{201C}Headset Microphone (Spatiand)\u{201D}, which macOS lets a program add only with this Mac\u{2019}s password: it is copied to /Library/Audio/Plug-Ins/HAL, and every sound on the Mac stops for a second while macOS takes it up. Until then an application here hears nothing of the buddy.")
            Button("Add the microphone device\u{2026}") { local.changeMicrophone(install: true) }.disabled(local.microphoneBusy)
        case .notCarried:
            note("This Spatiand was built without the microphone device, so an application here hears nothing of the buddy.", colour: .orange)
        }
        if !local.microphoneProblem.isEmpty { note(local.microphoneProblem, colour: .red) }
    }

    /// Whether this Mac plays what a device hears of it, how things stand with the driver that lets it
    /// be silent, and the button that puts that on or takes it off.
    @ViewBuilder private var hostSpeakersRows: some View {
        Picker("Played", selection: $hostSoundOnDeviceOnly) {
            Text("On this Mac too").tag(false)
            Text("On the device only").tag(true)
        }
        .onChange(of: hostSoundOnDeviceOnly) { _ in HostSpeakers.shared.settingChanged() }
        if hostSoundOnDeviceOnly {
            note("An application with no window on the device, and no screen shown there, is then heard nowhere: nor are this Mac\u{2019}s own alerts. This Mac has its usual output back when the device leaves, and while it is locked. Another output chosen by hand meanwhile stays.")
        }
        switch local.speakers {
        case .ready:
            note("\u{201C}Headset Speakers (Spatiand)\u{201D} is one of this Mac\u{2019}s sound outputs, and plays nowhere. It can also be chosen by hand, in System Settings \u{203A} Sound; then this Mac is silent until another is chosen there.")
            Button("Take the silent output off this Mac\u{2026}") { local.changeSpeakers(install: false) }.disabled(local.speakersBusy)
        case .outOfDate:
            note("This Spatiand has a newer \u{201C}Headset Speakers (Spatiand)\u{201D} than the one on this Mac.", colour: .orange)
            Button("Update the silent output\u{2026}") { local.changeSpeakers(install: true) }.disabled(local.speakersBusy)
        case .installedNotLoaded:
            note("\u{201C}Headset Speakers (Spatiand)\u{201D} is on this Mac, and macOS has not taken it up yet: restart this Mac.", colour: .orange)
            Button("Take the silent output off this Mac\u{2026}") { local.changeSpeakers(install: false) }.disabled(local.speakersBusy)
        case .notInstalled:
            note("\u{201C}On the device only\u{201D} needs a sound output of Spatiand\u{2019}s own on this Mac that plays nowhere, \u{201C}Headset Speakers (Spatiand)\u{201D}, which macOS lets a program add only with this Mac\u{2019}s password: it is copied to /Library/Audio/Plug-Ins/HAL, and every sound on the Mac stops for a second while macOS takes it up. Until then this Mac plays what the device hears.", colour: hostSoundOnDeviceOnly ? .orange : .secondary)
            Button("Add the silent output\u{2026}") { local.changeSpeakers(install: true) }.disabled(local.speakersBusy)
        case .notCarried:
            note("This Spatiand was built without its silent output, so this Mac plays what the device hears.", colour: .orange)
        }
        if !local.speakersProblem.isEmpty { note(local.speakersProblem, colour: .red) }
    }

    private var general: some View {
        Form {
            Section {
                Toggle("Start Spatiand when I log in", isOn: $local.atLogin)
                    .onChange(of: local.atLogin) { wanted in
                        if local.loginPutBack { local.loginPutBack = false; return }
                        do {
                            if wanted { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
                            local.loginProblem = ""
                        } catch {
                            local.loginProblem = "Could not change it: \(error.localizedDescription)"
                            let now = SMAppService.mainApp.status == .enabled
                            if now != wanted {
                                local.loginPutBack = true
                                local.atLogin = now
                            }
                        }
                    }
                if !local.loginProblem.isEmpty { note(local.loginProblem, colour: .red) }
            }
            Section("Keys") {
                Toggle("Control-Space opens the menu, Control-Tab these settings", isOn: $hotkeys)
                    // (And said again how it stands: the line below was made before they were asked for.)
                    .onChange(of: hotkeys) { _ in hotkeysChanged(); local.objectWillChange.send() }
                if hotkeys { note(hotkeyStatus()) }
            }
        }
        .formStyle(.grouped)
    }
}

final class SettingsWindow {
    private var window: NSWindow?
    private let hotkeyStatus: () -> String
    private let hotkeysChanged: () -> Void
    /// Told the window's number as it is opened, and nil as it closes: this Mac as a host shows it to
    /// a device like any other window (`MacHost.settingsWindow`).
    var onShown: ((CGWindowID?) -> Void)?

    init(hotkeyStatus: @escaping () -> String, hotkeysChanged: @escaping () -> Void = {}) {
        self.hotkeyStatus = hotkeyStatus
        self.hotkeysChanged = hotkeysChanged
    }

    func show() {
        if window == nil {
            let host = NSHostingController(rootView: SettingsView(hotkeyStatus: hotkeyStatus, hotkeysChanged: hotkeysChanged))
            let w = NSWindow(contentViewController: host)
            w.title = "Spatiand Settings"
            w.styleMask = [.titled, .closable]
            w.isReleasedWhenClosed = false
            window = w
            // (Kept for the next time, closed: this is all that says that it has.)
            NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: w, queue: nil) { [weak self] _ in self?.onShown?(nil) }
        }
        NSApp.activate(ignoringOtherApps: true)
        window?.center()
        window?.makeKeyAndOrderFront(nil)
        onShown?(CGWindowID(exactly: number))
    }

    var number: Int { window?.windowNumber ?? 0 }
}
