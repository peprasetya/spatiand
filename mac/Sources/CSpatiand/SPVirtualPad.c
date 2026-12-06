//
//  SPVirtualPad.c — see SPVirtualPad.h.
//

#include "SPVirtualPad.h"

#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/hid/IOHIDKeys.h>
#include <IOKit/hidsystem/IOHIDUserDevice.h>
#include <dispatch/dispatch.h>
#include <mach/mach_time.h>
#include <string.h>

// A game pad with sixteen buttons (fifteen used) and eight axes of sixteen bits, in one report
// with no number: two bytes of buttons, then the axes, little-endian.
static const uint8_t kDescriptor[] = {
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x05,       // Usage (Game Pad)
    0xA1, 0x01,       // Collection (Application)
    0x05, 0x09,       //   Usage Page (Button)
    0x19, 0x01,       //   Usage Minimum (1)
    0x29, 0x10,       //   Usage Maximum (16)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x10,       //   Report Count (16)
    0x81, 0x02,       //   Input (Data, Variable, Absolute)
    0x05, 0x01,       //   Usage Page (Generic Desktop)
    0x09, 0x30,       //   Usage (X)
    0x09, 0x31,       //   Usage (Y)
    0x09, 0x32,       //   Usage (Z)
    0x09, 0x33,       //   Usage (Rx)
    0x09, 0x34,       //   Usage (Ry)
    0x09, 0x35,       //   Usage (Rz)
    0x09, 0x36,       //   Usage (Slider)
    0x09, 0x37,       //   Usage (Dial)
    0x16, 0x01, 0x80, //   Logical Minimum (-32767)
    0x26, 0xFF, 0x7F, //   Logical Maximum (32767)
    0x75, 0x10,       //   Report Size (16)
    0x95, 0x08,       //   Report Count (8)
    0x81, 0x02,       //   Input (Data, Variable, Absolute)
    0xC0,             // End Collection
};

static IOHIDUserDeviceRef gPad = NULL;
static dispatch_queue_t gQueue = NULL;

static void Set(CFMutableDictionaryRef properties, CFStringRef key, int32_t number) {
    CFNumberRef value = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, &number);
    if (value != NULL) {
        CFDictionarySetValue(properties, key, value);
        CFRelease(value);
    }
}

bool sp_virtual_pad_create(void) {
    if (gPad != NULL) return true;
    CFMutableDictionaryRef properties = CFDictionaryCreateMutable(
        kCFAllocatorDefault, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    if (properties == NULL) return false;
    CFDataRef descriptor = CFDataCreate(kCFAllocatorDefault, kDescriptor, sizeof(kDescriptor));
    if (descriptor != NULL) {
        CFDictionarySetValue(properties, CFSTR(kIOHIDReportDescriptorKey), descriptor);
        CFRelease(descriptor);
    }
    // The Linux host's pad's numbers (Steam's virtual gamepad, `spatiand_pad::Identity`) and
    // its name, which is what an application's list of joysticks shows.
    Set(properties, CFSTR(kIOHIDVendorIDKey), 0x28DE);
    Set(properties, CFSTR(kIOHIDProductIDKey), 0x11FF);
    Set(properties, CFSTR(kIOHIDVersionNumberKey), 1);
    CFDictionarySetValue(properties, CFSTR(kIOHIDProductKey), CFSTR("Spatiand Gamepad"));
    CFDictionarySetValue(properties, CFSTR(kIOHIDManufacturerKey), CFSTR("Spatiand"));
    CFDictionarySetValue(properties, CFSTR(kIOHIDSerialNumberKey), CFSTR("spatiand-host"));
    CFDictionarySetValue(properties, CFSTR(kIOHIDTransportKey), CFSTR("Virtual"));
    IOHIDUserDeviceRef made = IOHIDUserDeviceCreateWithProperties(kCFAllocatorDefault, properties, 0);
    CFRelease(properties);
    if (made == NULL) return false;
    if (gQueue == NULL) gQueue = dispatch_queue_create("spatiand.virtual-pad", DISPATCH_QUEUE_SERIAL);
    IOHIDUserDeviceSetDispatchQueue(made, gQueue);
    // Released once it has stopped (`sp_virtual_pad_destroy` cancels it): one let go of while
    // it is still active is a crash, and the handler has to be said before it is activated.
    IOHIDUserDeviceSetCancelHandler(made, ^{ CFRelease(made); });
    IOHIDUserDeviceActivate(made);
    gPad = made;
    return true;
}

bool sp_virtual_pad_exists(void) { return gPad != NULL; }

bool sp_virtual_pad_report(uint16_t buttons, const int16_t axes[8]) {
    if (gPad == NULL || axes == NULL) return false;
    uint8_t report[18];
    report[0] = (uint8_t)(buttons & 0xFF);
    report[1] = (uint8_t)(buttons >> 8);
    for (int i = 0; i < 8; i++) {
        uint16_t value = (uint16_t)axes[i];
        report[2 + i * 2] = (uint8_t)(value & 0xFF);
        report[3 + i * 2] = (uint8_t)(value >> 8);
    }
    return IOHIDUserDeviceHandleReportWithTimeStamp(gPad, mach_absolute_time(), report, sizeof(report)) == kIOReturnSuccess;
}

void sp_virtual_pad_destroy(void) {
    if (gPad == NULL) return;
    IOHIDUserDeviceRef pad = gPad;
    gPad = NULL;
    IOHIDUserDeviceCancel(pad);
}
