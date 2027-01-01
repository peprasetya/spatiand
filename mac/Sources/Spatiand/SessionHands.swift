//  SessionHands.swift — what a device using this Mac has pressed here and not let go of yet.
//
//  A device says that a key or a button went down in a window and, later, that it came up in it. In
//  between, the window may have gone: Control-W closed it with Control held, a press on a tab put
//  another window in its place. The keyboard and the mouse are one for all of this Mac's windows, so
//  what is let go of is let go of whatever has become of its window, as on a Linux host (its
//  `input::apply`), and what is down in a window that goes is let go of with it, as in this Mac's own
//  room (`RoomWindows.letGoOfPress`): of a mouse button nothing more is said by then. Nor is a key down
//  any more once the device moves its keyboard, unless it says so again (`letGoOfKeys`).
//
//  Only the account of it: nothing here posts anything, `MacHost` does, on the main thread, where
//  the one it has is kept. `--selftest-local` holds it to its cases.

import Foundation

struct SessionHands {
    /// A key posted here as a key: as this Mac calls it, and to which program (nil: the system).
    struct Posted: Equatable {
        let mac: UInt16
        let pid: pid_t?
    }

    /// Every key that is down, by the device's code for it, and the window it went down in; the
    /// modifiers among them, which are not posted but ride on the keys that follow.
    private(set) var keys: [UInt32: UInt16] = [:]
    /// Those of them that were posted.
    private var postedAs: [UInt32: Posted] = [:]
    /// The mouse buttons that are down, by the device's code, and the window each went down in.
    private(set) var buttons: [Int: UInt16] = [:]

    func has(_ key: UInt32) -> Bool { keys[key] != nil }

    mutating func pressed(key: UInt32, in window: UInt16) { keys[key] = window }

    mutating func posted(key: UInt32, as this: Posted) { postedAs[key] = this }

    /// Let go of: what was posted for it and is to be let go of here, if anything was.
    mutating func released(key: UInt32) -> Posted? {
        keys[key] = nil
        return postedAs.removeValue(forKey: key)
    }

    mutating func pressed(button: Int, in window: UInt16) { buttons[button] = window }

    /// Let go of: whether it was down.
    mutating func released(button: Int) -> Bool { buttons.removeValue(forKey: button) != nil }

    /// Every key that is down: no longer down, and to be let go of here. The buttons stay as they are.
    mutating func letGoOfKeys() -> [Posted] {
        var up: [Posted] = []
        for (key, _) in keys {
            if let this = released(key: key) { up.append(this) }
        }
        return up
    }

    /// Everything down in this window, or (nil) in any: no longer down, and to be let go of here.
    mutating func letGo(of window: UInt16?) -> (keys: [Posted], buttons: [Int]) {
        var up: (keys: [Posted], buttons: [Int]) = ([], [])
        for (key, its) in keys where window == nil || its == window {
            if let this = released(key: key) { up.keys.append(this) }
        }
        for (button, its) in buttons where window == nil || its == window {
            if released(button: button) { up.buttons.append(button) }
        }
        return up
    }
}
