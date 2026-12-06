//  HostPad.swift — the wearer's controller, for what is played on this Mac from another device.
//
//  The session sends the whole state of its pad whenever it changes (`ClientMessage::Pad`), and
//  at rest when the wearer stops playing. A Linux host writes that into a gamepad of its own
//  making (crates/spatiand-host/src/pad.rs); this is the Mac's: the same report into the device
//  `SPVirtualPad` makes, in the same shape -- eight axes in the Linux pad's order, the D-pad as
//  four buttons after the eleven -- under the same name, "Spatiand Gamepad".
//
//  **It is made when this Mac begins to be a host, not when the first report arrives**: a
//  program reads the list of controllers once, as the Linux host's notes say.
//
//  **macOS may refuse to make it**, and on a Spatiand signed with a certificate of this Mac's
//  own it is expected to: a HID device made by a program needs root, or an entitlement Apple
//  grants (SPVirtualPad.h). Then this says so once, the settings say so, and everything else
//  goes on; the session's reports are taken and dropped, as on a Linux host without uinput.
//
//  No rumble comes back from here: the device is a plain HID game pad, which has no motors to
//  be asked for. (`HostMessage::Rumble` is never said by a Mac.)

import CSpatiand
import Foundation

final class HostPad {
    static let shared = HostPad()

    /// What the room's own reading of controllers (`PadInput`) passes over: this one is nobody's
    /// hands, and read there it would be the Mac's room playing itself.
    static let name = "Spatiand Gamepad"

    /// Whether the owner wants one (the settings; on unless turned off).
    static var wanted: Bool { Defaults.store.object(forKey: "hostGamepad") as? Bool ?? true }

    private(set) var refused = false
    private var last: (UInt16, [Int16])?
    private var played = false

    var exists: Bool { sp_virtual_pad_exists() }

    /// What the settings say of it.
    var state: String {
        if exists { return "Applications on this Mac see one controller, \u{201C}\(Self.name)\u{201D}." }
        if refused { return "macOS would not let Spatiand make a controller: that needs an entitlement from Apple, or Spatiand run as root. Applications here see none." }
        return "Made when this Mac begins to be used from other devices."
    }

    /// Make the controller, or say why there is none. Asked again, it is not made twice.
    func start() {
        guard Self.wanted, !exists else { return }
        if sp_virtual_pad_create() {
            refused = false
            print("host: gamepad: applications here will see one controller, \(Self.name), with eight axes")
            rest()
        } else if !refused {
            refused = true
            print("host: no gamepad: macOS would not make one (it needs the entitlement com.apple.developer.hid.virtual.device, or root); applications here will see no controller")
        }
    }

    func stop() {
        guard exists else { return }
        rest()
        sp_virtual_pad_destroy()
        last = nil
    }

    /// The setting changed.
    func follow(hosting: Bool) {
        if Self.wanted, hosting { start() } else { stop() }
    }

    /// What the session says the wearer is holding: `Pad`, as serde writes it.
    func apply(_ fields: [String: Any]) {
        func pair(_ key: String) -> (Double, Double) {
            let values = (fields[key] as? [Any])?.compactMap { ($0 as? NSNumber)?.doubleValue } ?? []
            return values.count == 2 ? (values[0], values[1]) : (0, 0)
        }
        let buttons = (fields["buttons"] as? NSNumber)?.intValue ?? 0
        let dpad = (fields["dpad"] as? NSNumber)?.intValue ?? 0
        let extra = (fields["extra"] as? [Any])?.compactMap { ($0 as? NSNumber)?.doubleValue } ?? []
        let (left, right, triggers) = (pair("left"), pair("right"), pair("triggers"))
        // The eleven buttons as they come, then the D-pad's four: up, down, left, right
        // (bits 0..3 of `dpad`), as the Linux pad has them.
        let bits = UInt16(truncatingIfNeeded: (buttons & 0x7FF) | ((dpad & 0xF) << 11))
        func axis(_ value: Double) -> Int16 { value.isFinite ? Int16(max(-1, min(1, value)) * 32767) : 0 }
        // A trigger is 0..1 on the wire and rests at the bottom of its axis here.
        func trigger(_ value: Double) -> Int16 { axis(value * 2 - 1) }
        // The wire's sticks have +y up; a HID stick's Y grows downwards.
        let axes: [Int16] = [
            axis(left.0), axis(-left.1), trigger(triggers.0),
            axis(right.0), axis(-right.1), trigger(triggers.1),
            axis(extra.count > 0 ? extra[0] : 0), axis(extra.count > 1 ? extra[1] : 0),
        ]
        if let last, last.0 == bits, last.1 == axes { return }
        last = (bits, axes)
        let atRest = bits == 0 && axes == Self.resting
        // The first time the wearer does something with it: the line that tells "nothing
        // arrived" from "the application does nothing with the controller it was given".
        if !played, !atRest {
            played = true
            print("host: gamepad: the session is playing here \u{2014} buttons \(String(bits, radix: 16)), sticks (\(left.0), \(left.1)) (\(right.0), \(right.1))\(exists ? "" : "; there is no controller on this Mac to give it to")")
        }
        guard exists else { return }
        if !axes.withUnsafeBufferPointer({ sp_virtual_pad_report(bits, $0.baseAddress) }) {
            print("host: gamepad: the device did not take a report")
        }
    }

    private static let resting: [Int16] = [0, 0, -32767, 0, 0, -32767, 0, 0]

    /// Let go of everything: the session has gone, or this Mac is locked. A stick left pushed
    /// over walks on.
    func rest() {
        last = (0, Self.resting)
        guard exists else { return }
        _ = Self.resting.withUnsafeBufferPointer { sp_virtual_pad_report(0, $0.baseAddress) }
    }
}
