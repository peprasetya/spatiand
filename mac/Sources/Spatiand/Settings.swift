//  Settings.swift — what the owner has chosen, kept between runs.

import Foundation

/// Where Spatiand's windows go.
enum Presentation: String, CaseIterable {
    /// In the glasses when they are plugged in, as windows on this Mac when they are not.
    case automatic
    /// Always as windows on this Mac, glasses or no glasses.
    case onThisMac

    var title: String {
        switch self {
        case .automatic: return "In the glasses when plugged in"
        case .onThisMac: return "Always on this Mac"
        }
    }
}

/// One place for the app's saved choices, under its own name rather than the executable's, so the
/// copy run from the build folder and the one in Spatiand.app see the same ones.
enum Defaults {
    static let store = UserDefaults(suiteName: "com.peprasetya.spatiand") ?? .standard
}

enum Settings {
    private static let defaults = Defaults.store

    static var presentation: Presentation {
        get { Presentation(rawValue: defaults.string(forKey: "presentation") ?? "") ?? .automatic }
        set { defaults.set(newValue.rawValue, forKey: "presentation") }
    }

    /// Whether Command stands in for Control in a remote window: a Mac user's copy and paste are
    /// Command, and on the other end they are Control.
    static var commandIsControl: Bool {
        defaults.object(forKey: "commandIsControl") as? Bool ?? true
    }

    /// The most video the host may send, in kbit/s: what this Mac's link to it can carry. A host
    /// that sends more than the link takes makes the picture stutter and drops the sound.
    static var maxKbit: Int {
        get { defaults.object(forKey: "maxKbit") as? Int ?? 10_000 }
        set { defaults.set(newValue, forKey: "maxKbit") }
    }

    /// Whether the glasses are put into their 3D mode, each eye with a half of the picture.
    static var glassesStereo: Bool {
        get { defaults.object(forKey: "glassesStereo") as? Bool ?? true }
        set { defaults.set(newValue, forKey: "glassesStereo") }
    }

    /// Whether this Mac's mouse, trackpad and keyboard steer the room while the glasses are on.
    static var captureInput: Bool {
        get { defaults.object(forKey: "captureInput") as? Bool ?? true }
        set { defaults.set(newValue, forKey: "captureInput") }
    }

    /// Where a window pinned to the glass sits (0 bottom right, then round) and how big.
    static var pinnedCorner: Int {
        get { defaults.integer(forKey: "pinnedCorner") }
        set { defaults.set(newValue, forKey: "pinnedCorner") }
    }
    static var pinnedLarge: Bool {
        get { defaults.bool(forKey: "pinnedLarge") }
        set { defaults.set(newValue, forKey: "pinnedLarge") }
    }

    /// Whether the buddy said not to be reminded of macOS's "Allow notifications when mirroring or
    /// sharing the display" switch (NotificationReminder): never asked again once said.
    static var mirroringReminderDeclined: Bool {
        get { defaults.bool(forKey: "mirroringReminderDeclined") }
        set { defaults.set(newValue, forKey: "mirroringReminderDeclined") }
    }

    /// Whether other devices may use this Mac's windows: it listens on a port, so it is off until asked for.
    static var hostEnabled: Bool {
        get { defaults.bool(forKey: "hostEnabled") }
        set { defaults.set(newValue, forKey: "hostEnabled") }
    }

    /// Whether the sound of a Mac application with a window in the room is taken from the Mac's speakers and placed
    /// at that window.
    static var soundPlacement: Bool {
        get { defaults.object(forKey: "soundPlacement") as? Bool ?? true }
        set { defaults.set(newValue, forKey: "soundPlacement") }
    }

    /// Whether the Mac's notifications are shown in the glasses, under the clock.
    static var notifications: Bool {
        get { defaults.object(forKey: "notifications") as? Bool ?? true }
        set { defaults.set(newValue, forKey: "notifications"); Notices.shared.settingChanged() }
    }

    /// Whether two fingers pressed hard on the trackpad are a deep click, as a Force click is
    /// with one, three, four or five (macOS gives two fingers none; the pad taps to confirm it).
    /// Off until the owner has felt it.
    static var deepClickTwoFingers: Bool {
        get { defaults.object(forKey: "deepClickTwoFingers") as? Bool ?? false }
        set { defaults.set(newValue, forKey: "deepClickTwoFingers") }
    }

    /// How hard, as macOS's pressure from 0 to 1: an ordinary click is about 0.1 at most.
    static var deepClickTwoFingersPressure: Double {
        get { defaults.object(forKey: "deepClickTwoFingersPressure") as? Double ?? 0.6 }
        set { defaults.set(newValue, forKey: "deepClickTwoFingersPressure") }
    }

    /// This Mac's own browser, by its bundle's identifier: the one it opened links with before Spatiand was made
    /// to (`MacLinks.change`). Nil where that is not known.
    static var browserBefore: String? {
        get { defaults.string(forKey: "browserBefore") }
        set { defaults.set(newValue, forKey: "browserBefore") }
    }

    /// Whether this Mac is to be silent while a device uses it, the device hearing it (`HostSpeakers`).
    static var soundOnDeviceOnly: Bool {
        defaults.object(forKey: "hostSoundOnDeviceOnly") as? Bool ?? false
    }

    /// Whether this Mac's own screens are kept black while a device uses it and nobody is at it (`Curtain`).
    static var darkScreens: Bool {
        defaults.object(forKey: "hostDarkScreens") as? Bool ?? true
    }

    /// The Mac's sound output before Spatiand's own was made that (`HostSpeakers`), by its UID; nil where
    /// there is none to put back.
    static var outputBefore: String? {
        get { defaults.string(forKey: "outputBefore") }
        set { defaults.set(newValue, forKey: "outputBefore") }
    }

    static var hotkeys: Bool {
        defaults.object(forKey: "hotkeys") as? Bool ?? true
    }

    /// The UID of the device Spatiand's sound plays into; `nil` follows the Mac's own output.
    static var audioOutputUID: String? {
        // (The settings window's "Same as this Mac" is kept as no letters at all.)
        get { defaults.string(forKey: "audioOutputUID").flatMap { $0.isEmpty ? nil : $0 } }
        set { defaults.set(newValue, forKey: "audioOutputUID") }
    }
}
