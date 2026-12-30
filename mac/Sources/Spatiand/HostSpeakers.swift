//  HostSpeakers.swift — what this Mac does with its sound while a device uses it.
//
//  A Deck or a Beam Pro using this Mac's windows hears each application's sound (`MacAudio`), and
//  the Mac goes on playing it as well. For a Mac that is to be silent meanwhile there is a sound
//  output of Spatiand's own that plays nowhere, "Headset Speakers (Spatiand)": a small driver the
//  app carries (mac/speakers), beside the microphone's and apart from it. `MacAudio` takes an
//  application's sound from the application, not from what the Mac plays it with, so the device is
//  to hear it all the same.
//
//  * **It is on this Mac only once the owner puts it there**, with this Mac's password (`install`),
//    and can then be chosen by hand like any other output, in macOS's Sound settings.
//  * **Or by a choice in the settings that is kept** ("On the device only"): then it is made the
//    Mac's default output as a device begins using this Mac, and the one before it is put back as the
//    device leaves, the Mac is locked, the host stops or the choice is changed -- as the default input
//    is for the microphone (`HostMicrophone`). Once each time: another output chosen by hand
//    meanwhile is left as it is, then and after (`next`). An application set to an output of its own
//    goes on playing into that.
//  * What there was before is kept on disk (`Settings.outputBefore`): a Spatiand that ended badly is
//    not to leave a silent Mac, and the next one puts it back as it starts.
//
//  All of it on the main thread, by Core Audio's public calls, with nothing looked at by the clock.

import CoreAudio
import Foundation

final class HostSpeakers {
    static let shared = HostSpeakers()

    /// The device's UID, as the driver says it (SpatiandMicrophone.c's kDeviceUID, built as this one).
    static let uid = "com.peprasetya.spatiand.speakers"
    static let installedPath = "/Library/Audio/Plug-Ins/HAL/SpatiandSpeakers.driver"
    /// The driver the app carries, if it was built with one (mac/make-app.sh).
    static var carriedPath: String? {
        guard let resources = Bundle.main.resourcePath else { return nil }
        let path = resources + "/SpatiandSpeakers.driver"
        return FileManager.default.fileExists(atPath: path) ? path : nil
    }

    /// How things stand with the driver.
    var presence: HostMicrophone.Presence {
        HostMicrophone.presence(loaded: device() != nil, installed: Self.installedPath, carried: Self.carriedPath)
    }

    // MARK: which output is to be set when, and what is put back

    /// What is to be done with the Mac's default output now. Outputs are named by their UIDs.
    enum Step: Equatable {
        case nothing
        /// Make Spatiand's device the output, and keep the one there is.
        case take(keep: String)
        /// Make this one, kept before, the output again.
        case giveBack(String)
        /// The Mac has another output than Spatiand set: that one stays, and nothing is put back any more.
        case forget
    }

    /// `wanted`: the Mac is to be silent now. `taken`: Spatiand's device was made the output already
    /// since the device came. `now`: the output there is. `kept`: the one before Spatiand's.
    static func next(wanted: Bool, taken: Bool, now: String?, mine: String, kept: String?) -> Step {
        guard let now else { return .nothing }
        if wanted {
            // (Spatiand's already, by the owner's own hand: nothing is changed, so nothing is put back.)
            return now == mine || taken ? .nothing : .take(keep: now)
        }
        guard let kept else { return .nothing }
        return now == mine ? .giveBack(kept) : .forget
    }

    /// Whether this is the app itself, which alone changes the Mac's output: a test host beside it
    /// (`--serve-host`) does not.
    private var started = false
    private var attached = false
    private var locked = false
    private var taken = false
    /// The output last set here, and when: Core Audio may say the one before it for a moment longer.
    private var lastSet: (uid: String, at: Date)?

    /// Spatiand has started, whether or not this Mac is a host: one that ended badly may have left
    /// the Mac playing into a device nobody hears.
    func start() {
        started = true
        follow()
    }

    /// A device has begun using this Mac, or has gone; or the Mac was locked or unlocked.
    func use(attached: Bool, locked: Bool) {
        self.attached = attached
        self.locked = locked
        follow()
        if !attached { taken = false }
    }

    /// The choice was changed, or the driver put on this Mac: followed at once, though an output was
    /// chosen by hand since the device came.
    func settingChanged() {
        taken = false
        follow()
    }

    private func follow() {
        guard started else { return }
        guard let mine = device() else {
            // (Taken off this Mac: what was kept is for no later day.)
            if !FileManager.default.fileExists(atPath: Self.installedPath) { Settings.outputBefore = nil }
            return
        }
        switch Self.next(wanted: Settings.soundOnDeviceOnly && attached && !locked, taken: taken, now: output(), mine: Self.uid, kept: Settings.outputBefore) {
        case .nothing:
            break
        case .take(let before):
            // (Kept first: from the moment it is set, there is something to put back.)
            Settings.outputBefore = before
            if makeOutput(mine, Self.uid) {
                taken = true
                print("host: sound: this Mac is silent while the device is here; the device hears it")
            } else {
                Settings.outputBefore = nil
                print("host: sound: macOS would not make \u{201C}Headset Speakers (Spatiand)\u{201D} this Mac's output; it goes on playing")
            }
        case .giveBack(let before):
            // The one it had, or, that one gone, the Mac's own speakers, or any that can be its output.
            let there = HostMicrophone.device(withUID: before)
            guard let back = there ?? other(than: mine), makeOutput(back, HostMicrophone.uid(of: back) ?? before) else {
                print("host: sound: this Mac's own output could not be put back; choose one in macOS's Sound settings")
                return
            }
            Settings.outputBefore = nil
            taken = false
            print("host: sound: this Mac plays into \(there == nil ? "another output, its own being gone" : "its own output again")")
        case .forget:
            Settings.outputBefore = nil
        }
    }

    // MARK: Core Audio, by the microphone's small pieces

    /// The device, if coreaudiod has it.
    private func device() -> AudioObjectID? { HostMicrophone.device(withUID: Self.uid) }

    /// The Mac's default output, by its UID.
    private func output() -> String? {
        if let lastSet, abs(lastSet.at.timeIntervalSinceNow) < 1 { return lastSet.uid }
        guard let now = HostMicrophone.number(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyDefaultOutputDevice),
              now != kAudioObjectUnknown else { return nil }
        return HostMicrophone.uid(of: now)
    }

    private func makeOutput(_ device: AudioObjectID, _ uid: String) -> Bool {
        var a = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDefaultOutputDevice, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
        var id = device
        guard AudioObjectSetPropertyData(AudioObjectID(kAudioObjectSystemObject), &a, 0, nil, UInt32(MemoryLayout<AudioObjectID>.size), &id) == noErr else { return false }
        lastSet = (uid, Date())
        return true
    }

    private func other(than mine: AudioObjectID) -> AudioObjectID? {
        let others = HostMicrophone.objects(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyDevices).filter {
            $0 != mine && !HostMicrophone.objects($0, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput).isEmpty
                && HostMicrophone.number($0, kAudioDevicePropertyDeviceCanBeDefaultDevice, kAudioObjectPropertyScopeOutput) ?? 0 != 0
        }
        return others.first { HostMicrophone.number($0, kAudioDevicePropertyTransportType) == kAudioDeviceTransportTypeBuiltIn } ?? others.first
    }

    // MARK: putting the driver on this Mac

    /// Copy the driver the app carries to where coreaudiod loads drivers from, as the microphone's is
    /// (`HostMicrophone.install`): macOS asks for this Mac's password, and every sound on the Mac stops
    /// for a second. `done` says nil, or what went wrong, on the main thread.
    func install(done: @escaping (String?) -> Void) {
        guard let carried = Self.carriedPath else { done("This Spatiand was built without the driver."); return }
        let (from, to) = (HostMicrophone.quoted(carried), HostMicrophone.quoted(Self.installedPath))
        HostMicrophone.shared.privileged("/bin/mkdir -p /Library/Audio/Plug-Ins/HAL && /bin/rm -rf \(to) && /usr/bin/ditto \(from) \(to) && /usr/sbin/chown -R root:wheel \(to) && (/usr/bin/killall coreaudiod || /usr/bin/true)",
                                         prompt: "Spatiand is adding \u{201C}Headset Speakers (Spatiand)\u{201D} to this Mac\u{2019}s sound devices.", done: done)
    }

    /// Take the driver off this Mac again, its own output put back first if Spatiand changed it.
    func remove(done: @escaping (String?) -> Void) {
        let was = attached
        attached = false
        follow()
        attached = was
        HostMicrophone.shared.privileged("/bin/rm -rf \(HostMicrophone.quoted(Self.installedPath)) && (/usr/bin/killall coreaudiod || /usr/bin/true)",
                                         prompt: "Spatiand is taking \u{201C}Headset Speakers (Spatiand)\u{201D} off this Mac\u{2019}s sound devices.", done: done)
    }
}
