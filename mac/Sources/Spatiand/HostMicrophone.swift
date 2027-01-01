//  HostMicrophone.swift — the buddy's microphone, for an application on this Mac that listens.
//
//  A Deck or a Beam Pro using this Mac's windows has the only microphone that is any use: the
//  one on the buddy. A Linux host makes it a source in its sound graph, there from the start
//  and quiet until the buddy speaks, and asks the session for it only while an application is
//  recording (docs/remote.md, "The buddy's microphone"). This is the Mac's half of the same:
//
//  * **The device** is "Headset Microphone (Spatiand)", a sound input of this Mac's made by a
//    small driver the app carries (mac/microphone/SpatiandMicrophone.c). macOS has no way to
//    add a sound device from inside a program: the driver has to be in
//    /Library/Audio/Plug-Ins/HAL, which takes this Mac's password, once (`install`). Until it
//    is there nothing here does anything, and the settings say so.
//  * **The session is asked for the microphone only while an application here records from
//    that device** (`HostMessage::Microphone`), as the Linux host asks: a microphone in
//    somebody's room is not open because a program on another machine happens to be running.
//  * **What the session sends is played into the device** (`heard`): Opus, decoded by the Mac's
//    own decoder, or samples from a session that could not encode. Never more than a tenth of a
//    second waits to be played: late sound is worse than missing sound, as on the Linux host.
//  * **While a device is using this Mac, the device is the Mac's microphone** -- its default
//    input, put back as it was when the device leaves. A Linux host points the applications it
//    starts at its source and moves the ones that choose their own; a Mac's applications are
//    whatever is running, each following the Mac's default input unless told otherwise, so the
//    default is what there is to move. An application set to a microphone of its own choosing
//    keeps it, and is pointed at this one in its own settings.

import AVFoundation
import AudioToolbox
import CoreAudio
import CSpatiand
import Foundation

final class HostMicrophone {
    static let shared = HostMicrophone()

    /// The device's UID, as the driver says it (SpatiandMicrophone.c's kDeviceUID).
    static let uid = "com.peprasetya.spatiand.microphone"
    static let installedPath = "/Library/Audio/Plug-Ins/HAL/SpatiandMicrophone.driver"
    /// The driver the app carries, if it was built with one (mac/make-app.sh).
    static var carriedPath: String? {
        guard let resources = Bundle.main.resourcePath else { return nil }
        let path = resources + "/SpatiandMicrophone.driver"
        return FileManager.default.fileExists(atPath: path) ? path : nil
    }

    /// Whether the owner wants the buddy's microphone passed to this Mac (the settings; on
    /// unless turned off -- and nothing until the driver is installed).
    static var wanted: Bool { Defaults.store.object(forKey: "hostMicrophone") as? Bool ?? true }

    enum Presence { case ready, installedNotLoaded, outOfDate, notInstalled, notCarried }

    /// How things stand with the driver.
    var presence: Presence {
        Self.presence(loaded: device() != nil, installed: Self.installedPath, carried: Self.carriedPath)
    }

    /// The same for either driver of Spatiand's (`HostSpeakers` has the other).
    static func presence(loaded: Bool, installed: String, carried: String?) -> Presence {
        if loaded { return version(of: installed) < version(of: carried) ? .outOfDate : .ready }
        if FileManager.default.fileExists(atPath: installed) { return .installedNotLoaded }
        return carried == nil ? .notCarried : .notInstalled
    }

    private static func version(of path: String?) -> Int {
        guard let path, let info = NSDictionary(contentsOfFile: path + "/Contents/Info.plist"),
              let version = info["CFBundleVersion"] as? String else { return 0 }
        return Int(version) ?? 0
    }

    // MARK: Core Audio, in small pieces (`HostSpeakers` uses them too)

    private static func address(_ selector: AudioObjectPropertySelector, _ scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    }

    static func number(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector, _ scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> UInt32? {
        var a = address(selector, scope)
        var value: UInt32 = 0
        var size = UInt32(MemoryLayout<UInt32>.size)
        return AudioObjectGetPropertyData(object, &a, 0, nil, &size, &value) == noErr ? value : nil
    }

    static func objects(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector, _ scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> [AudioObjectID] {
        var a = address(selector, scope)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(object, &a, 0, nil, &size) == noErr, size > 0 else { return [] }
        var list = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
        guard AudioObjectGetPropertyData(object, &a, 0, nil, &size, &list) == noErr else { return [] }
        return Array(list.prefix(Int(size) / MemoryLayout<AudioObjectID>.size))
    }

    static func uid(of device: AudioObjectID) -> String? {
        var a = address(kAudioDevicePropertyDeviceUID)
        var value: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        guard AudioObjectGetPropertyData(device, &a, 0, nil, &size, &value) == noErr, let value else { return nil }
        return value.takeRetainedValue() as String
    }

    static func device(withUID uid: String) -> AudioObjectID? {
        var a = address(kAudioHardwarePropertyTranslateUIDToDevice)
        var found = AudioObjectID(kAudioObjectUnknown)
        var size = UInt32(MemoryLayout<AudioObjectID>.size)
        var name = uid as CFString
        let status = withUnsafePointer(to: &name) {
            AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &a, UInt32(MemoryLayout<CFString>.size), $0, &size, &found)
        }
        return status == noErr && found != kAudioObjectUnknown ? found : nil
    }

    /// The device, if coreaudiod has it.
    func device() -> AudioObjectID? { Self.device(withUID: Self.uid) }

    private static func defaultInput() -> AudioObjectID? { DefaultDevice.input.now }

    @discardableResult
    private static func setDefaultInput(_ device: AudioObjectID) -> Bool { DefaultDevice.input.set(device) }

    // MARK: the Mac's microphone while a device is using it

    /// Whether this is the app itself, which alone changes the Mac's microphone, as its output (`HostSpeakers`):
    /// a test host left the Mac on the buddy's as it ended, and as it began took it from a session of the app's.
    private var changes = false

    /// Spatiand has started, whether or not this Mac is a host: a Mac left on the buddy's microphone by a
    /// Spatiand that ended badly gets its own back.
    func begin() {
        changes = true
        restoreInput()
    }

    /// The microphone this Mac had before a device began using it, by UID: kept on disk, so that
    /// a Spatiand that ended badly does not leave the Mac listening to a device nobody feeds.
    private static var previousInput: String? {
        get { Defaults.store.string(forKey: "hostMicrophonePrevious") }
        set { Defaults.store.set(newValue, forKey: "hostMicrophonePrevious") }
    }

    /// A device has begun using this Mac: the buddy's microphone is this Mac's from now.
    func attached() {
        said = false
        take()
    }

    /// Make the buddy's microphone this Mac's, remembering the one it had.
    private func take() {
        guard changes, Self.wanted, let mine = device() else { return }
        if let now = Self.defaultInput(), now != mine {
            // (With no name, still one that was there: `restoreInput` finds another.)
            Self.previousInput = Self.uid(of: now) ?? ""
            if Self.setDefaultInput(mine) {
                print("host: microphone: this Mac's microphone is the buddy's while the device is here")
            } else {
                Self.previousInput = nil
                print("host: microphone: macOS would not make the buddy's microphone this Mac's; an application has to choose it")
            }
        }
    }

    /// The device has gone: the Mac's microphone is its own again, and nothing more is played.
    func detached() {
        said = false
        stopPlaying()
        restoreInput()
    }

    /// The setting was turned on or off, or the driver put on this Mac, perhaps with a device
    /// attached: the Mac's microphone follows at once. (The session is told at the next look,
    /// `word`.)
    func settingChanged(attached: Bool) {
        if Self.wanted {
            if attached { take() }
        } else {
            stopPlaying()
            restoreInput()
        }
    }

    /// Give the Mac its own microphone back, if it is still on the buddy's: the one it had, or,
    /// that one gone, any other. Also done when Spatiand starts (`begin`). Not where nothing was kept: the
    /// buddy's was this Mac's by the owner's own hand then, and stays.
    private func restoreInput() {
        guard changes, Self.previousInput != nil else { return }
        guard let mine = device(), Self.defaultInput() == mine else { Self.previousInput = nil; return }
        let was = Self.previousInput.flatMap { Self.device(withUID: $0) }
        let other = was ?? Self.objects(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyDevices).first {
            $0 != mine && !Self.objects($0, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput).isEmpty
        }
        if let other, Self.setDefaultInput(other) { print("host: microphone: this Mac's microphone is its own again") }
        Self.previousInput = nil
    }

    // MARK: whether an application here is listening

    /// Whether the session has been told the microphone is wanted.
    private var said = false

    /// Whether any program but this one is recording from the device now.
    func listened() -> Bool {
        guard let mine = device() else { return false }
        if #available(macOS 14.2, *) {
            let me = ProcessInfo.processInfo.processIdentifier
            for process in Self.objects(AudioObjectID(kAudioObjectSystemObject), kAudioHardwarePropertyProcessObjectList) {
                guard let pid = Self.number(process, kAudioProcessPropertyPID), pid_t(bitPattern: pid) != me,
                      Self.number(process, kAudioProcessPropertyIsRunningInput) ?? 0 != 0 else { continue }
                if Self.objects(process, kAudioProcessPropertyDevices, kAudioObjectPropertyScopeInput).contains(mine) { return true }
            }
            return false
        }
        // Before macOS 14.2 Core Audio does not say who: someone is using the device, and while
        // this program is not playing into it, that someone is listening.
        if playing { return said }
        return Self.number(mine, kAudioDevicePropertyDeviceIsRunningSomewhere) ?? 0 != 0
    }

    /// Looked at every second while a device is attached (`MacHost.tick`): what to say to the
    /// session now, if it has changed -- true to ask for the buddy's microphone, false to let
    /// it go -- or nil.
    func word(locked: Bool = false) -> Bool? {
        let wanted = Self.wanted && !locked && listened()
        guard wanted != said else { return nil }
        said = wanted
        print("host: microphone: \(wanted ? "an application here is listening; asking the session for the buddy's microphone" : "nothing here is listening any more")")
        if !wanted { stopPlaying() }
        return wanted
    }

    /// For a session that arrives while something is already listening: said to it at once.
    var askedFor: Bool { said }

    // MARK: what the session sends, played into the device

    private let lock = NSLock()
    /// What waits to be played, mono at 48 kHz (under `lock`).
    private var waiting: [Float] = []
    private var primed = false
    private var procID: AudioDeviceIOProcID?
    private var playingOn = AudioObjectID(kAudioObjectUnknown)
    /// Where what arrives is decoded; and where the device asks for the next piece to play.
    private let queue = DispatchQueue(label: "spatiand.hostmicrophone", qos: .userInteractive)
    private let playQueue = DispatchQueue(label: "spatiand.hostmicrophone.play", qos: .userInteractive)
    private var playing: Bool { procID != nil }
    private var decoder: OpusVoice?
    private var complained = false
    private var heardSome = false

    private static let rate = 48_000.0
    /// Playing begins once this much is in hand, and again after running dry: 40 ms.
    private static let cushion = 1_920
    /// More than this waiting would be heard as delay: what does not fit is dropped. A tenth of
    /// a second -- the Linux host's sixty milliseconds and this end's own cushion.
    private static let ceiling = 4_800

    /// Hear what the session's transport gives (`sp_host_on_voice`), on its thread.
    func listen() {
        sp_host_on_voice(Unmanaged.passUnretained(self).toOpaque()) { user, coding, rate, channels, data, length in
            guard let user else { return }
            let me = Unmanaged<HostMicrophone>.fromOpaque(user).takeUnretainedValue()
            guard let data, length > 0 else { me.queue.async { me.ended() }; return }
            let bytes = Data(bytes: data, count: length)
            me.queue.async { me.heard(coding: coding, rate: Double(rate), channels: Int(channels), bytes) }
        }
    }

    /// This Mac is a host.
    func start() { listen() }

    /// One piece of the buddy's voice (on `queue`).
    private func heard(coding: Int32, rate: Double, channels: Int, _ bytes: Data) {
        guard Self.wanted, said else { return }
        guard rate == Self.rate, channels >= 1 else {
            if !complained { complained = true; print("host: microphone: the session sends \(Int(rate)) Hz x \(channels), which this Mac's device is not; not played") }
            return
        }
        var mono: [Float]
        if coding == 1 {
            if decoder == nil || decoder?.channels != channels { decoder = OpusVoice(rate: rate, channels: channels) }
            guard let decoder else {
                if !complained { complained = true; print("host: microphone: this Mac has no Opus decoder; the buddy cannot be heard here") }
                return
            }
            guard let decoded = decoder.decode(bytes) else { return }
            mono = decoded
        } else {
            let frames = bytes.count / (2 * channels)
            mono = [Float](repeating: 0, count: frames)
            bytes.withUnsafeBytes { raw in
                let samples = raw.bindMemory(to: Int16.self)
                for f in 0..<frames {
                    var sum: Float = 0
                    for c in 0..<channels { sum += Float(Int16(littleEndian: samples[f * channels + c])) / 32768 }
                    mono[f] = sum / Float(channels)
                }
            }
        }
        guard !mono.isEmpty else { return }
        if !heardSome {
            heardSome = true
            print("host: microphone: the buddy's voice is arriving (\(coding == 1 ? "Opus" : "samples")); played into \u{201C}Headset Microphone (Spatiand)\u{201D}")
        }
        lock.lock()
        if waiting.count + mono.count <= Self.ceiling {
            waiting.append(contentsOf: mono)
            if !primed, waiting.count >= Self.cushion { primed = true }
        }
        lock.unlock()
        if !playing { startPlaying() }
    }

    /// The session stopped sending (on `queue`). The device stays, and goes quiet.
    private func ended() {
        decoder = nil
        heardSome = false
        print("host: microphone: the session stopped sending; the device here stays and goes quiet")
    }

    private func startPlaying() {
        guard procID == nil, let mine = device() else { return }
        var made: AudioDeviceIOProcID?
        let status = AudioDeviceCreateIOProcIDWithBlock(&made, mine, playQueue) { [weak self] _, _, _, output, _ in
            let buffers = UnsafeMutableAudioBufferListPointer(output)
            guard let self else {
                for buffer in buffers { if let data = buffer.mData { memset(data, 0, Int(buffer.mDataByteSize)) } }
                return
            }
            self.lock.lock()
            defer { self.lock.unlock() }
            for buffer in buffers {
                guard let data = buffer.mData else { continue }
                let held = max(1, Int(buffer.mNumberChannels))
                let frames = Int(buffer.mDataByteSize) / (MemoryLayout<Float>.size * held)
                let out = data.assumingMemoryBound(to: Float.self)
                // Nothing in hand, or not yet a cushion's worth: silence, which is what a
                // microphone in a quiet room gives.
                let take = self.primed ? min(frames, self.waiting.count) : 0
                for f in 0..<frames {
                    let value = f < take ? self.waiting[f] : 0
                    for c in 0..<held { out[f * held + c] = value }
                }
                if take > 0 { self.waiting.removeFirst(take) }
                if self.primed, self.waiting.isEmpty { self.primed = false }
            }
        }
        guard status == noErr, let made else {
            print("host: microphone: the device could not be played into (\(status))")
            return
        }
        // Only its output is this program's business: its input is the applications'.
        var usage = AudioHardwareIOProcStreamUsage(mIOProc: unsafeBitCast(made, to: UnsafeMutableRawPointer.self), mNumberStreams: 1, mStreamIsOn: (0))
        var a = Self.address(kAudioDevicePropertyIOProcStreamUsage, kAudioObjectPropertyScopeInput)
        AudioObjectSetPropertyData(mine, &a, 0, nil, UInt32(MemoryLayout<AudioHardwareIOProcStreamUsage>.size), &usage)
        guard AudioDeviceStart(mine, made) == noErr else {
            AudioDeviceDestroyIOProcID(mine, made)
            print("host: microphone: the device would not start")
            return
        }
        procID = made
        playingOn = mine
    }

    private func stopPlaying() {
        queue.async { [self] in
            if let procID, playingOn != kAudioObjectUnknown {
                AudioDeviceStop(playingOn, procID)
                AudioDeviceDestroyIOProcID(playingOn, procID)
            }
            procID = nil
            playingOn = AudioObjectID(kAudioObjectUnknown)
            lock.lock()
            waiting.removeAll(keepingCapacity: true)
            primed = false
            lock.unlock()
        }
    }

    // MARK: putting the driver on this Mac

    /// Copy the driver the app carries to where coreaudiod loads drivers from, and have
    /// coreaudiod start again so that it does. **macOS asks for this Mac's password** (its own
    /// panel: an administrator's), and every sound on the Mac stops for a second while its
    /// sound service starts again. `done` says nil, or what went wrong, on the main thread.
    func install(done: @escaping (String?) -> Void) {
        guard let carried = Self.carriedPath else { done("This Spatiand was built without the driver."); return }
        privileged("/bin/mkdir -p /Library/Audio/Plug-Ins/HAL && /bin/rm -rf \(Self.quoted(Self.installedPath)) && /usr/bin/ditto \(Self.quoted(carried)) \(Self.quoted(Self.installedPath)) && /usr/sbin/chown -R root:wheel \(Self.quoted(Self.installedPath)) && (/usr/bin/killall coreaudiod || /usr/bin/true)",
                   prompt: "Spatiand is adding \u{201C}Headset Microphone (Spatiand)\u{201D} to this Mac\u{2019}s sound devices.", done: done)
    }

    /// Take the driver off this Mac again.
    func remove(done: @escaping (String?) -> Void) {
        stopPlaying()
        restoreInput()
        privileged("/bin/rm -rf \(Self.quoted(Self.installedPath)) && (/usr/bin/killall coreaudiod || /usr/bin/true)",
                   prompt: "Spatiand is taking \u{201C}Headset Microphone (Spatiand)\u{201D} off this Mac\u{2019}s sound devices.", done: done)
    }

    /// For a shell: in single quotes, with any of its own closed, escaped and opened again.
    static func quoted(_ path: String) -> String {
        "'" + path.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    /// Run a shell command as root, through macOS's own way of asking for the password.
    func privileged(_ command: String, prompt: String, done: @escaping (String?) -> Void) {
        func script(_ text: String) -> String {
            "\"" + text.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"") + "\""
        }
        let source = "do shell script \(script(command)) with prompt \(script(prompt)) with administrator privileges"
        DispatchQueue.global(qos: .userInitiated).async {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
            process.arguments = ["-e", source]
            let errors = Pipe()
            process.standardError = errors
            process.standardOutput = Pipe()
            var problem: String?
            do {
                try process.run()
                let said = String(data: errors.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
                process.waitUntilExit()
                if process.terminationStatus != 0 {
                    // (-128: the password panel was cancelled.)
                    problem = said.contains("-128") ? "Cancelled." : said.trimmingCharacters(in: .whitespacesAndNewlines)
                    if problem?.isEmpty ?? true { problem = "It did not work (\(process.terminationStatus))." }
                }
            } catch {
                problem = error.localizedDescription
            }
            // coreaudiod takes a moment to come back with its drivers.
            let result = problem
            DispatchQueue.main.asyncAfter(deadline: .now() + (result == nil ? 2.0 : 0.0)) {
                if result == nil {
                    // It is another coreaudiod: what was being played into the device went to the one
                    // before (the next of the buddy's voice begins it again), as did who listens.
                    self.stopPlaying()
                    AudioEvents.shared.again()
                    DefaultDevice.input.hearAnew()
                    DefaultDevice.output.hearAnew()
                }
                done(result)
            }
        }
    }

    // MARK: a test with no session

    /// `Spatiand --selftest-host-mic`: a tone is played into the device as the buddy's voice
    /// would be, and what an application would record from it is measured. Says what it found
    /// and returns whether the tone came out.
    static func selfTest() -> Bool {
        let mic = shared
        guard let mine = mic.device() else {
            print("host microphone: the device is not on this Mac (\(mic.presence)); install it from Spatiand's settings first")
            return false
        }
        print("host microphone: the device is here, object \(mine)")
        var peak: Float = 0
        var frames = 0
        let reading = DispatchQueue(label: "spatiand.hostmicrophone.test")
        var reader: AudioDeviceIOProcID?
        let status = AudioDeviceCreateIOProcIDWithBlock(&reader, mine, reading) { _, input, _, _, _ in
            for buffer in UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: input)) {
                guard let data = buffer.mData else { continue }
                let count = Int(buffer.mDataByteSize) / MemoryLayout<Float>.size
                let samples = data.assumingMemoryBound(to: Float.self)
                for i in 0..<count { peak = max(peak, abs(samples[i])) }
                frames += count
            }
        }
        guard status == noErr, let reader, AudioDeviceStart(mine, reader) == noErr else {
            print("host microphone: the device could not be recorded from (\(status))")
            return false
        }
        // As a session's samples arrive: ten milliseconds at a time, 440 Hz.
        mic.said = true
        var phase = 0.0
        for _ in 0..<200 {
            var pcm = Data(count: 480 * 2)
            pcm.withUnsafeMutableBytes { raw in
                let samples = raw.bindMemory(to: Int16.self)
                for i in 0..<480 {
                    samples[i] = Int16(sin(phase) * 12_000).littleEndian
                    phase += 2 * .pi * 440 / 48_000
                }
            }
            mic.queue.async { mic.heard(coding: 0, rate: 48_000, channels: 1, pcm) }
            Thread.sleep(forTimeInterval: 0.01)
        }
        Thread.sleep(forTimeInterval: 0.3)
        AudioDeviceStop(mine, reader)
        AudioDeviceDestroyIOProcID(mine, reader)
        mic.said = false
        mic.stopPlaying()
        Thread.sleep(forTimeInterval: 0.2)
        print("host microphone: recorded \(frames) samples from the device, peak \(peak) (the tone played in peaks at about 0.37)")
        let listening = mic.listened()
        print("host microphone: with nothing recording, an application is \(listening ? "still said to be listening (wrong)" : "not said to be listening (right)")")
        return peak > 0.1 && !listening
    }
}

/// The Mac's default input, or its default output, as Spatiand sets it. On the main thread.
///
/// **macOS changes it a moment after it was asked to** (AudioHardware.h, AudioObjectSetPropertyData: not
/// to be considered changed until the listeners have been called), and where a device takes over from
/// another, or from its own link of before, the Mac's own is put back and Spatiand's made the default
/// again in one go: read back in between it could still be Spatiand's, nothing was set, and the Mac
/// listened to its own for as long as that device was here. So what was asked for is what it is
/// (`Asked`), until macOS says that it has changed.
final class DefaultDevice {
    static let input = DefaultDevice(kAudioHardwarePropertyDefaultInputDevice)
    static let output = DefaultDevice(kAudioHardwarePropertyDefaultOutputDevice)

    /// What was asked for and macOS has not said done, the oldest first.
    struct Asked<Device: Equatable> {
        private var asked: [(device: Device, at: Date)] = []
        /// Longer than macOS takes, its sound service starting again included: asked for before that and
        /// never said done, it was not done.
        static var longest: TimeInterval { 5 }

        /// Another device is asked for; `actual` is the one there was.
        mutating func ask(_ device: Device, actual: Device?, at: Date = Date()) {
            asked.removeAll { abs($0.at.timeIntervalSince(at)) >= Self.longest }
            // (The one there is already: no change comes of it, and no word.)
            if asked.isEmpty, device == actual { return }
            asked.append((device, at))
        }

        /// macOS says that it has changed, and is `actual` now: that one and those asked for before it are
        /// done. One that was not asked for was chosen by somebody else, after all of these.
        mutating func heard(_ actual: Device?) {
            if let done = asked.lastIndex(where: { $0.device == actual }) { asked.removeFirst(done + 1) } else { asked.removeAll() }
        }

        /// The one it is to be taken for, or nil: the one macOS says.
        func last(at: Date = Date()) -> Device? {
            asked.last.flatMap { abs($0.at.timeIntervalSince(at)) < Self.longest ? $0.device : nil }
        }
    }

    private let selector: AudioObjectPropertySelector
    private var asked = Asked<AudioObjectID>()
    private var hearing = false

    private init(_ selector: AudioObjectPropertySelector) { self.selector = selector }

    private var actual: AudioObjectID? {
        HostMicrophone.number(AudioObjectID(kAudioObjectSystemObject), selector).flatMap { $0 == kAudioObjectUnknown ? nil : $0 }
    }

    var now: AudioObjectID? { asked.last() ?? actual }

    /// Whether macOS took it.
    func set(_ device: AudioObjectID) -> Bool {
        hear()
        let before = actual
        var a = address
        var id = device
        guard AudioObjectSetPropertyData(AudioObjectID(kAudioObjectSystemObject), &a, 0, nil, UInt32(MemoryLayout<AudioObjectID>.size), &id) == noErr else { return false }
        asked.ask(device, actual: before)
        return true
    }

    /// The Mac's sound service has been started again, and may have forgotten who listens.
    func hearAnew() { hearing = false }

    private var address: AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
    }

    /// From the first time Spatiand sets it: until then there is nothing to be told.
    private func hear() {
        guard !hearing else { return }
        var a = address
        hearing = AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &a, DispatchQueue.main, { [weak self] _, _ in
            guard let self else { return }
            self.asked.heard(self.actual)
        }) == noErr
    }
}

/// The buddy's voice as the session's encoder made it -- Opus, twenty milliseconds a packet --
/// turned back into samples by the Mac's own decoder (AudioToolbox, through AVAudioConverter).
/// The Linux host does the same with its FFmpeg (crates/spatiand-host/src/voice.rs): the two
/// ends agree on a codec, not on a library.
private final class OpusVoice {
    let channels: Int
    private let from: AVAudioFormat
    private let to: AVAudioFormat
    private let converter: AVAudioConverter

    init?(rate: Double, channels: Int) {
        var description = AudioStreamBasicDescription(
            mSampleRate: rate, mFormatID: kAudioFormatOpus, mFormatFlags: 0, mBytesPerPacket: 0,
            mFramesPerPacket: UInt32(rate / 50), mBytesPerFrame: 0, mChannelsPerFrame: UInt32(channels),
            mBitsPerChannel: 0, mReserved: 0)
        guard let from = AVAudioFormat(streamDescription: &description),
              let to = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: rate, channels: AVAudioChannelCount(channels), interleaved: false),
              let converter = AVAudioConverter(from: from, to: to) else { return nil }
        self.channels = channels
        self.from = from
        self.to = to
        self.converter = converter
    }

    /// One packet in, the samples it held out, as one channel. A packet that will not decode
    /// is a click, not a reason to stop.
    func decode(_ packet: Data) -> [Float]? {
        guard !packet.isEmpty else { return nil }
        let compressed = AVAudioCompressedBuffer(format: from, packetCapacity: 1, maximumPacketSize: packet.count)
        packet.copyBytes(to: compressed.data.assumingMemoryBound(to: UInt8.self), count: packet.count)
        compressed.byteLength = UInt32(packet.count)
        compressed.packetCount = 1
        compressed.packetDescriptions?.pointee = AudioStreamPacketDescription(mStartOffset: 0, mVariableFramesInPacket: 0, mDataByteSize: UInt32(packet.count))
        // (An Opus packet holds at most 120 ms.)
        guard let out = AVAudioPCMBuffer(pcmFormat: to, frameCapacity: 5_760) else { return nil }
        var given = false
        var error: NSError?
        let status = converter.convert(to: out, error: &error) { _, state in
            if given {
                state.pointee = .noDataNow
                return nil
            }
            given = true
            state.pointee = .haveData
            return compressed
        }
        guard status != .error, let samples = out.floatChannelData else { return nil }
        let frames = Int(out.frameLength)
        guard frames > 0 else { return nil }
        var mono = [Float](repeating: 0, count: frames)
        for c in 0..<channels {
            let channel = samples[c]
            for f in 0..<frames { mono[f] += channel[f] / Float(channels) }
        }
        return mono
    }
}
