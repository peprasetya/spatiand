//
//  SPVirtualPad.h — a game controller of this Mac's that nobody is holding.
//
//  A Deck or a Beam Pro using this Mac's windows sends the state of the wearer's controller
//  (`ClientMessage::Pad`). A Linux host writes it into a uinput device, which is how a game
//  there is played from the headset (docs/remote.md, "A controller for an application on
//  another machine"). macOS's nearest thing is IOHIDUserDevice: a HID device made by a program,
//  which the Mac then lists like one on a cable. This makes one in the shape of the Linux
//  host's pad -- "Spatiand Gamepad", eight axes, the D-pad as buttons -- and `HostPad.swift`
//  writes the session's reports into it.
//
//  **macOS lets only some programs make one.** A program that is not root needs the
//  entitlement com.apple.developer.hid.virtual.device, which Apple grants to a developer
//  account and which a certificate made on this Mac cannot carry. So `sp_virtual_pad_create`
//  can fail, says so, and the host goes on without a controller, as a Linux host does without
//  /dev/uinput. See docs/mac.md, "The Mac as a host".
//

#ifndef SP_VIRTUAL_PAD_H
#define SP_VIRTUAL_PAD_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/// Make the controller. False if macOS would not: nothing is left behind. Once made it lasts
/// until `sp_virtual_pad_destroy`, or the program's end.
bool sp_virtual_pad_create(void);
/// Whether there is one.
bool sp_virtual_pad_exists(void);
/// What is held now. `buttons`: bits 0-10 A, B, X, Y, left bumper, right bumper, left stick,
/// right stick, start, select, guide (`spatiand_pad::BUTTON_CODES`' order, which is the wire's),
/// bits 11-14 the D-pad's up, down, left, right. `axes`: left X, left Y, left trigger, right X,
/// right Y, right trigger and the two spare ones a head goes on, each -32767..32767 with +Y
/// down and a trigger at rest at -32767. False if the device would not take it.
bool sp_virtual_pad_report(uint16_t buttons, const int16_t axes[8]);
void sp_virtual_pad_destroy(void);

#ifdef __cplusplus
}
#endif

#endif
