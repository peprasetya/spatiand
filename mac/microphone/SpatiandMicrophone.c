//  SpatiandMicrophone.c — the buddy's microphone, as a sound input device of this Mac's.
//
//  A Deck or a Beam Pro using this Mac's windows sends the buddy's voice when an application
//  here listens (docs/remote.md, "The buddy's microphone"). A Linux host makes that a source in
//  its sound graph with a program PipeWire already has; macOS has no such thing, and the one
//  way it gives to add a sound device without hardware is this: an AudioServerPlugIn, a driver
//  in user space that coreaudiod loads from /Library/Audio/Plug-Ins/HAL. So this is that
//  driver, as small as one can be, and Spatiand carries it in its bundle (mac/make-app.sh).
//
//  **One device, "Headset Microphone (Spatiand)", that hears what is played into it.** It has
//  an input, which applications record from, and an output that only Spatiand plays to
//  (`HostMicrophone.swift`): what goes into the output at one moment comes out of the input at
//  the same moment of the device's own clock. Nothing else is needed between the app and the
//  driver -- no socket, no shared memory, which a driver in coreaudiod's sandbox would have to
//  be allowed -- because playing sound to a device is something any program may do.
//
//  **It is there from the moment it is installed, and quiet until the buddy speaks**: the rule
//  the Linux host's source follows, for the reason found there -- a program reads the list of
//  microphones once. Nothing played into it, it gives silence.
//
//  It is never the Mac's output: it says it cannot be the default output, so macOS's Sound
//  settings do not offer it as one, and nothing the Mac plays is ever heard by whoever an
//  application here is talking to.
//
//  One sample rate (48 kHz, what the session sends) and one channel (a voice is one thing), as
//  32-bit floats; an application that wants another shape is given it by Core Audio's own
//  conversion, as with any microphone. No volume and no mute: those are the buddy's device's.
//
//  Written 2026-12-06 from the AudioServerPlugIn interface (CoreAudio/AudioServerPlugIn.h).
//
//  **The same source, built with SPATIAND_SPEAKERS, is another driver** (../speakers/build.sh): one
//  device, "Headset Speakers (Spatiand)", a sound output that plays nowhere. What the Mac plays
//  into it is dropped: a device using this Mac hears each application by a capture of its own
//  (`MacAudio`), so with this as the Mac's output only the device hears them (`HostSpeakers`). It
//  can be the Mac's default output, has two channels and has no input, so no program can record
//  what the Mac plays from it. It has its own bundle, identifiers and install: neither driver
//  needs the other, and what is under the switch is all that differs. Without the switch this file
//  is the microphone's as it was.

#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CoreFoundation.h>
#include <mach/mach_time.h>
#include <pthread.h>
#include <string.h>

// MARK: what there is

enum {
    kObject_PlugIn = kAudioObjectPlugInObject,
    kObject_Device = 2,
    kObject_Input = 3,
    kObject_Output = 4,
};

#define kManufacturer CFSTR("Spatiand")
#define kSampleRate 48000.0
#ifdef SPATIAND_SPEAKERS
#define kDeviceName CFSTR("Headset Speakers (Spatiand)")
// What `HostSpeakers.swift` finds it by; keep the two in step.
#define kDeviceUID CFSTR("com.peprasetya.spatiand.speakers")
#define kDeviceModelUID CFSTR("com.peprasetya.spatiand.speakers.model")
#define kChannels 2
#else
#define kDeviceName CFSTR("Headset Microphone (Spatiand)")
// What `HostMicrophone.swift` finds it by; keep the two in step.
#define kDeviceUID CFSTR("com.peprasetya.spatiand.microphone")
#define kDeviceModelUID CFSTR("com.peprasetya.spatiand.microphone.model")
#define kChannels 1
#endif
// How often the device says what time it is, in frames; and how much sound it holds, which is
// far more than is ever between what is played in and what is recorded out (two IO cycles).
#define kZeroTimeStampPeriod 16384
#define kRingFrames 65536

static AudioServerPlugInHostRef gHost = NULL;
static pthread_mutex_t gStateMutex = PTHREAD_MUTEX_INITIALIZER;
static UInt32 gRefCount = 1;
static UInt32 gIORunning = 0;
static Float64 gHostTicksPerFrame = 0;
static UInt64 gAnchorHostTime = 0;
static UInt64 gTimeStamps = 0;
#ifndef SPATIAND_SPEAKERS
static Float32 gRing[kRingFrames * kChannels];
#endif

static AudioStreamBasicDescription TheFormat(void) {
    AudioStreamBasicDescription format;
    memset(&format, 0, sizeof(format));
    format.mSampleRate = kSampleRate;
    format.mFormatID = kAudioFormatLinearPCM;
    format.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked;
    format.mBytesPerPacket = sizeof(Float32) * kChannels;
    format.mFramesPerPacket = 1;
    format.mBytesPerFrame = sizeof(Float32) * kChannels;
    format.mChannelsPerFrame = kChannels;
    format.mBitsPerChannel = 32;
    return format;
}

// MARK: every property, in one place
//
// One function answers "is there such a property", "how big is it" and "what is it", so the
// three can never disagree -- which is what makes coreaudiod drop a device without a word.
// With `out` NULL it only says the size. A CFString is made for the caller, who releases it.

#define ANSWER(type, value)                                    \
    do {                                                       \
        *outSize = sizeof(type);                               \
        if (out != NULL) {                                     \
            if (capacity < sizeof(type)) return kAudioHardwareBadPropertySizeError; \
            *((type *)out) = (value);                          \
        }                                                      \
        return kAudioHardwareNoError;                          \
    } while (0)

#define ANSWER_STRING(string)                                  \
    do {                                                       \
        *outSize = sizeof(CFStringRef);                        \
        if (out != NULL) {                                     \
            if (capacity < sizeof(CFStringRef)) return kAudioHardwareBadPropertySizeError; \
            *((CFStringRef *)out) = CFStringCreateCopy(NULL, (string)); \
        }                                                      \
        return kAudioHardwareNoError;                          \
    } while (0)

// A list of objects, of which the caller may have room for fewer.
static OSStatus AnswerObjects(const AudioObjectID *objects, UInt32 count, UInt32 capacity, UInt32 *outSize, void *out) {
    if (out == NULL) {
        *outSize = count * sizeof(AudioObjectID);
        return kAudioHardwareNoError;
    }
    UInt32 room = capacity / sizeof(AudioObjectID);
    if (room > count) room = count;
    if (room > 0) memcpy(out, objects, room * sizeof(AudioObjectID));
    *outSize = room * sizeof(AudioObjectID);
    return kAudioHardwareNoError;
}

static OSStatus PlugInProperty(const AudioObjectPropertyAddress *address, UInt32 qualifierSize, const void *qualifier,
                               UInt32 capacity, UInt32 *outSize, void *out) {
    static const AudioObjectID device[] = { kObject_Device };
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass: ANSWER(AudioClassID, kAudioObjectClassID);
        case kAudioObjectPropertyClass: ANSWER(AudioClassID, kAudioPlugInClassID);
        case kAudioObjectPropertyOwner: ANSWER(AudioObjectID, kAudioObjectUnknown);
        case kAudioObjectPropertyManufacturer: ANSWER_STRING(kManufacturer);
        case kAudioObjectPropertyOwnedObjects:
        case kAudioPlugInPropertyDeviceList: return AnswerObjects(device, 1, capacity, outSize, out);
        case kAudioPlugInPropertyBoxList: return AnswerObjects(device, 0, capacity, outSize, out);
        case kAudioPlugInPropertyTranslateUIDToDevice: {
            AudioObjectID found = kAudioObjectUnknown;
            if (out != NULL) {
                if (qualifierSize != sizeof(CFStringRef) || qualifier == NULL) return kAudioHardwareBadPropertySizeError;
                CFStringRef uid = *((const CFStringRef *)qualifier);
                if (uid != NULL && CFStringCompare(uid, kDeviceUID, 0) == kCFCompareEqualTo) found = kObject_Device;
            }
            ANSWER(AudioObjectID, found);
        }
        case kAudioPlugInPropertyTranslateUIDToBox: ANSWER(AudioObjectID, kAudioObjectUnknown);
        case kAudioPlugInPropertyResourceBundle: ANSWER_STRING(CFSTR(""));
        default: return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus DeviceProperty(const AudioObjectPropertyAddress *address, UInt32 capacity, UInt32 *outSize, void *out) {
#ifndef SPATIAND_SPEAKERS
    static const AudioObjectID both[] = { kObject_Input, kObject_Output };
    static const AudioObjectID input[] = { kObject_Input };
#endif
    static const AudioObjectID output[] = { kObject_Output };
    static const AudioObjectID self[] = { kObject_Device };
#ifndef SPATIAND_SPEAKERS
    Boolean isOutput = address->mScope == kAudioObjectPropertyScopeOutput;
#endif
    Boolean isInput = address->mScope == kAudioObjectPropertyScopeInput;
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass: ANSWER(AudioClassID, kAudioObjectClassID);
        case kAudioObjectPropertyClass: ANSWER(AudioClassID, kAudioDeviceClassID);
        case kAudioObjectPropertyOwner: ANSWER(AudioObjectID, kObject_PlugIn);
        case kAudioObjectPropertyName: ANSWER_STRING(kDeviceName);
        case kAudioObjectPropertyManufacturer: ANSWER_STRING(kManufacturer);
        case kAudioDevicePropertyDeviceUID: ANSWER_STRING(kDeviceUID);
        case kAudioDevicePropertyModelUID: ANSWER_STRING(kDeviceModelUID);
        case kAudioObjectPropertyOwnedObjects:
        case kAudioDevicePropertyStreams:
#ifdef SPATIAND_SPEAKERS
            return AnswerObjects(output, isInput ? 0 : 1, capacity, outSize, out);
#else
            if (isInput) return AnswerObjects(input, 1, capacity, outSize, out);
            if (isOutput) return AnswerObjects(output, 1, capacity, outSize, out);
            return AnswerObjects(both, 2, capacity, outSize, out);
#endif
        case kAudioObjectPropertyControlList: return AnswerObjects(self, 0, capacity, outSize, out);
        case kAudioDevicePropertyRelatedDevices: return AnswerObjects(self, 1, capacity, outSize, out);
        case kAudioDevicePropertyTransportType: ANSWER(UInt32, kAudioDeviceTransportTypeVirtual);
        case kAudioDevicePropertyClockDomain: ANSWER(UInt32, 0);
        case kAudioDevicePropertyDeviceIsAlive: ANSWER(UInt32, 1);
        case kAudioDevicePropertyDeviceIsRunning: {
            pthread_mutex_lock(&gStateMutex);
            UInt32 running = gIORunning > 0 ? 1 : 0;
            pthread_mutex_unlock(&gStateMutex);
            ANSWER(UInt32, running);
        }
#ifdef SPATIAND_SPEAKERS
        // What the Mac plays into, its alerts too, and never a microphone.
        case kAudioDevicePropertyDeviceCanBeDefaultDevice:
        case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice: ANSWER(UInt32, isInput ? 0 : 1);
#else
        // A microphone, and never the Mac's speakers: what the Mac plays must not be what an
        // application here sends to whoever it is talking to.
        case kAudioDevicePropertyDeviceCanBeDefaultDevice:
        case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice: ANSWER(UInt32, isOutput ? 0 : 1);
#endif
        case kAudioDevicePropertyLatency: ANSWER(UInt32, 0);
        case kAudioDevicePropertySafetyOffset: ANSWER(UInt32, 0);
        case kAudioDevicePropertyNominalSampleRate: ANSWER(Float64, kSampleRate);
        case kAudioDevicePropertyAvailableNominalSampleRates: {
            AudioValueRange only = { kSampleRate, kSampleRate };
            ANSWER(AudioValueRange, only);
        }
        case kAudioDevicePropertyIsHidden: ANSWER(UInt32, 0);
        case kAudioDevicePropertyZeroTimeStampPeriod: ANSWER(UInt32, kZeroTimeStampPeriod);
        case kAudioDevicePropertyPreferredChannelsForStereo: {
            *outSize = 2 * sizeof(UInt32);
            if (out != NULL) {
                if (capacity < 2 * sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
                ((UInt32 *)out)[0] = 1;
#ifdef SPATIAND_SPEAKERS
                ((UInt32 *)out)[1] = 2;
#else
                ((UInt32 *)out)[1] = 1;
#endif
            }
            return kAudioHardwareNoError;
        }
        case kAudioDevicePropertyPreferredChannelLayout: {
            // (One description is what the structure already holds.)
#ifdef SPATIAND_SPEAKERS
            UInt32 size = (UInt32)(sizeof(AudioChannelLayout) + sizeof(AudioChannelDescription));
#else
            UInt32 size = (UInt32)sizeof(AudioChannelLayout);
#endif
            *outSize = size;
            if (out != NULL) {
                if (capacity < size) return kAudioHardwareBadPropertySizeError;
                AudioChannelLayout *layout = (AudioChannelLayout *)out;
                memset(layout, 0, size);
                layout->mChannelLayoutTag = kAudioChannelLayoutTag_UseChannelDescriptions;
#ifdef SPATIAND_SPEAKERS
                AudioChannelDescription *channels = layout->mChannelDescriptions;
                layout->mNumberChannelDescriptions = 2;
                channels[0].mChannelLabel = kAudioChannelLabel_Left;
                channels[1].mChannelLabel = kAudioChannelLabel_Right;
#else
                layout->mNumberChannelDescriptions = 1;
                layout->mChannelDescriptions[0].mChannelLabel = kAudioChannelLabel_Mono;
#endif
            }
            return kAudioHardwareNoError;
        }
        default: return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus StreamProperty(AudioObjectID stream, const AudioObjectPropertyAddress *address, UInt32 capacity, UInt32 *outSize, void *out) {
    static const AudioObjectID none[] = { kAudioObjectUnknown };
    Boolean isInput = stream == kObject_Input;
    switch (address->mSelector) {
        case kAudioObjectPropertyBaseClass: ANSWER(AudioClassID, kAudioObjectClassID);
        case kAudioObjectPropertyClass: ANSWER(AudioClassID, kAudioStreamClassID);
        case kAudioObjectPropertyOwner: ANSWER(AudioObjectID, kObject_Device);
        case kAudioObjectPropertyOwnedObjects: return AnswerObjects(none, 0, capacity, outSize, out);
#ifdef SPATIAND_SPEAKERS
        case kAudioObjectPropertyName: ANSWER_STRING(CFSTR("What this Mac plays"));
#else
        case kAudioObjectPropertyName: ANSWER_STRING(isInput ? CFSTR("The buddy's voice") : CFSTR("From Spatiand"));
#endif
        case kAudioStreamPropertyIsActive: ANSWER(UInt32, 1);
        case kAudioStreamPropertyDirection: ANSWER(UInt32, isInput ? 1 : 0);
        case kAudioStreamPropertyTerminalType:
            ANSWER(UInt32, isInput ? kAudioStreamTerminalTypeMicrophone : kAudioStreamTerminalTypeLine);
        case kAudioStreamPropertyStartingChannel: ANSWER(UInt32, 1);
        case kAudioStreamPropertyLatency: ANSWER(UInt32, 0);
        case kAudioStreamPropertyVirtualFormat:
        case kAudioStreamPropertyPhysicalFormat: ANSWER(AudioStreamBasicDescription, TheFormat());
        case kAudioStreamPropertyAvailableVirtualFormats:
        case kAudioStreamPropertyAvailablePhysicalFormats: {
            AudioStreamRangedDescription only;
            memset(&only, 0, sizeof(only));
            only.mFormat = TheFormat();
            only.mSampleRateRange.mMinimum = kSampleRate;
            only.mSampleRateRange.mMaximum = kSampleRate;
            ANSWER(AudioStreamRangedDescription, only);
        }
        default: return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus Property(AudioObjectID object, const AudioObjectPropertyAddress *address, UInt32 qualifierSize,
                         const void *qualifier, UInt32 capacity, UInt32 *outSize, void *out) {
    UInt32 unused = 0;
    if (outSize == NULL) outSize = &unused;
    if (address == NULL) return kAudioHardwareIllegalOperationError;
    switch (object) {
        case kObject_PlugIn: return PlugInProperty(address, qualifierSize, qualifier, capacity, outSize, out);
        case kObject_Device: return DeviceProperty(address, capacity, outSize, out);
#ifndef SPATIAND_SPEAKERS
        case kObject_Input:
#endif
        case kObject_Output: return StreamProperty(object, address, capacity, outSize, out);
        default: return kAudioHardwareBadObjectError;
    }
}

// MARK: the driver's interface

static AudioServerPlugInDriverInterface gInterface;
static AudioServerPlugInDriverInterface *gInterfacePointer = &gInterface;
static AudioServerPlugInDriverRef gDriver = &gInterfacePointer;

static HRESULT Mic_QueryInterface(void *driver, REFIID uuid, LPVOID *outInterface) {
    if (driver != gDriver || outInterface == NULL) return kAudioHardwareBadObjectError;
    CFUUIDRef asked = CFUUIDCreateFromUUIDBytes(NULL, uuid);
    HRESULT answer = E_NOINTERFACE;
    if (asked != NULL && (CFEqual(asked, IUnknownUUID) || CFEqual(asked, kAudioServerPlugInDriverInterfaceUUID))) {
        pthread_mutex_lock(&gStateMutex);
        gRefCount += 1;
        pthread_mutex_unlock(&gStateMutex);
        *outInterface = gDriver;
        answer = S_OK;
    }
    if (asked != NULL) CFRelease(asked);
    return answer;
}

static ULONG Mic_AddRef(void *driver) {
    if (driver != gDriver) return 0;
    pthread_mutex_lock(&gStateMutex);
    if (gRefCount < UINT32_MAX) gRefCount += 1;
    ULONG count = gRefCount;
    pthread_mutex_unlock(&gStateMutex);
    return count;
}

static ULONG Mic_Release(void *driver) {
    if (driver != gDriver) return 0;
    pthread_mutex_lock(&gStateMutex);
    if (gRefCount > 0) gRefCount -= 1;
    ULONG count = gRefCount;
    pthread_mutex_unlock(&gStateMutex);
    return count;
}

static OSStatus Mic_Initialize(AudioServerPlugInDriverRef driver, AudioServerPlugInHostRef host) {
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    gHost = host;
    struct mach_timebase_info timebase;
    mach_timebase_info(&timebase);
    Float64 ticksPerSecond = 1000000000.0 * (Float64)timebase.denom / (Float64)timebase.numer;
    gHostTicksPerFrame = ticksPerSecond / kSampleRate;
    return kAudioHardwareNoError;
}

static OSStatus Mic_CreateDevice(AudioServerPlugInDriverRef driver, CFDictionaryRef description,
                                 const AudioServerPlugInClientInfo *client, AudioObjectID *outDevice) {
    (void)driver; (void)description; (void)client; (void)outDevice;
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus Mic_DestroyDevice(AudioServerPlugInDriverRef driver, AudioObjectID device) {
    (void)driver; (void)device;
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus Mic_AddDeviceClient(AudioServerPlugInDriverRef driver, AudioObjectID device, const AudioServerPlugInClientInfo *client) {
    (void)client;
    return driver == gDriver && device == kObject_Device ? kAudioHardwareNoError : kAudioHardwareBadObjectError;
}

static OSStatus Mic_RemoveDeviceClient(AudioServerPlugInDriverRef driver, AudioObjectID device, const AudioServerPlugInClientInfo *client) {
    (void)client;
    return driver == gDriver && device == kObject_Device ? kAudioHardwareNoError : kAudioHardwareBadObjectError;
}

// Nothing about the device ever changes, so there is never a change to perform or abandon.
static OSStatus Mic_PerformDeviceConfigurationChange(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt64 action, void *info) {
    (void)driver; (void)device; (void)action; (void)info;
    return kAudioHardwareNoError;
}

static OSStatus Mic_AbortDeviceConfigurationChange(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt64 action, void *info) {
    (void)driver; (void)device; (void)action; (void)info;
    return kAudioHardwareNoError;
}

static Boolean Mic_HasProperty(AudioServerPlugInDriverRef driver, AudioObjectID object, pid_t client, const AudioObjectPropertyAddress *address) {
    (void)client;
    if (driver != gDriver) return false;
    UInt32 size = 0;
    return Property(object, address, 0, NULL, 0, &size, NULL) == kAudioHardwareNoError;
}

static Boolean IsFormat(const AudioObjectPropertyAddress *address) {
    return address->mSelector == kAudioStreamPropertyVirtualFormat || address->mSelector == kAudioStreamPropertyPhysicalFormat;
}

static OSStatus Mic_IsPropertySettable(AudioServerPlugInDriverRef driver, AudioObjectID object, pid_t client,
                                       const AudioObjectPropertyAddress *address, Boolean *outSettable) {
    (void)client;
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    if (outSettable == NULL) return kAudioHardwareIllegalOperationError;
    UInt32 size = 0;
    OSStatus status = Property(object, address, 0, NULL, 0, &size, NULL);
    if (status != kAudioHardwareNoError) return status;
    // Only a stream's format and the device's rate, and only to what they already are (see `Mic_SetPropertyData`).
    *outSettable = ((object == kObject_Input || object == kObject_Output) && IsFormat(address))
        || (object == kObject_Device && address->mSelector == kAudioDevicePropertyNominalSampleRate);
    return kAudioHardwareNoError;
}

static OSStatus Mic_GetPropertyDataSize(AudioServerPlugInDriverRef driver, AudioObjectID object, pid_t client,
                                        const AudioObjectPropertyAddress *address, UInt32 qualifierSize, const void *qualifier, UInt32 *outSize) {
    (void)client;
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    if (outSize == NULL) return kAudioHardwareIllegalOperationError;
    return Property(object, address, qualifierSize, qualifier, 0, outSize, NULL);
}

static OSStatus Mic_GetPropertyData(AudioServerPlugInDriverRef driver, AudioObjectID object, pid_t client,
                                    const AudioObjectPropertyAddress *address, UInt32 qualifierSize, const void *qualifier,
                                    UInt32 capacity, UInt32 *outSize, void *out) {
    (void)client;
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    if (outSize == NULL || out == NULL) return kAudioHardwareIllegalOperationError;
    return Property(object, address, qualifierSize, qualifier, capacity, outSize, out);
}

// **Asked to be what it already is, it agrees; asked for anything else, it says no.** A
// program that sets a microphone's format before it records (many do, to the format it has
// just read) must not be refused, and there is nothing else this device can be.
static OSStatus Mic_SetPropertyData(AudioServerPlugInDriverRef driver, AudioObjectID object, pid_t client,
                                    const AudioObjectPropertyAddress *address, UInt32 qualifierSize, const void *qualifier,
                                    UInt32 size, const void *data) {
    (void)client; (void)qualifierSize; (void)qualifier;
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    if (address == NULL || data == NULL) return kAudioHardwareIllegalOperationError;
    if ((object == kObject_Input || object == kObject_Output) && IsFormat(address)) {
        if (size != sizeof(AudioStreamBasicDescription)) return kAudioHardwareBadPropertySizeError;
        const AudioStreamBasicDescription *asked = (const AudioStreamBasicDescription *)data;
        AudioStreamBasicDescription have = TheFormat();
        if (asked->mFormatID != have.mFormatID || asked->mSampleRate != have.mSampleRate
            || asked->mChannelsPerFrame != have.mChannelsPerFrame || asked->mBitsPerChannel != have.mBitsPerChannel
            || (asked->mFormatFlags & kAudioFormatFlagIsFloat) == 0) {
            return kAudioDeviceUnsupportedFormatError;
        }
        return kAudioHardwareNoError;
    }
    if (object == kObject_Device && address->mSelector == kAudioDevicePropertyNominalSampleRate) {
        if (size != sizeof(Float64)) return kAudioHardwareBadPropertySizeError;
        return *((const Float64 *)data) == kSampleRate ? kAudioHardwareNoError : kAudioHardwareIllegalOperationError;
    }
    UInt32 unused = 0;
    OSStatus known = Property(object, address, 0, NULL, 0, &unused, NULL);
    return known == kAudioHardwareNoError ? kAudioHardwareUnsupportedOperationError : known;
}

// MARK: sound

static OSStatus Mic_StartIO(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client) {
    (void)client;
    if (driver != gDriver || device != kObject_Device) return kAudioHardwareBadObjectError;
    pthread_mutex_lock(&gStateMutex);
    if (gIORunning == 0) {
        // The device's clock starts now, with nothing in it.
        gTimeStamps = 0;
        gAnchorHostTime = mach_absolute_time();
#ifndef SPATIAND_SPEAKERS
        memset(gRing, 0, sizeof(gRing));
#endif
    }
    if (gIORunning < UINT32_MAX) gIORunning += 1;
    pthread_mutex_unlock(&gStateMutex);
    return kAudioHardwareNoError;
}

static OSStatus Mic_StopIO(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client) {
    (void)client;
    if (driver != gDriver || device != kObject_Device) return kAudioHardwareBadObjectError;
    pthread_mutex_lock(&gStateMutex);
    if (gIORunning > 0) gIORunning -= 1;
    pthread_mutex_unlock(&gStateMutex);
    return kAudioHardwareNoError;
}

// The device's clock is the Mac's own, read as a sample count: a mark every kZeroTimeStampPeriod
// frames from when it started, which is all a device with no hardware has to keep time by.
static OSStatus Mic_GetZeroTimeStamp(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client,
                                     Float64 *outSampleTime, UInt64 *outHostTime, UInt64 *outSeed) {
    (void)client;
    if (driver != gDriver || device != kObject_Device) return kAudioHardwareBadObjectError;
    pthread_mutex_lock(&gStateMutex);
    Float64 ticksPerPeriod = gHostTicksPerFrame * (Float64)kZeroTimeStampPeriod;
    UInt64 now = mach_absolute_time();
    UInt64 next = gAnchorHostTime + (UInt64)((Float64)(gTimeStamps + 1) * ticksPerPeriod);
    if (next <= now) gTimeStamps += 1;
    *outSampleTime = (Float64)(gTimeStamps * kZeroTimeStampPeriod);
    *outHostTime = gAnchorHostTime + (UInt64)((Float64)gTimeStamps * ticksPerPeriod);
    *outSeed = 1;
    pthread_mutex_unlock(&gStateMutex);
    return kAudioHardwareNoError;
}

static OSStatus Mic_WillDoIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client, UInt32 operation,
                                      Boolean *outWillDo, Boolean *outInPlace) {
    (void)client;
    if (driver != gDriver || device != kObject_Device) return kAudioHardwareBadObjectError;
#ifdef SPATIAND_SPEAKERS
    Boolean will = operation == kAudioServerPlugInIOOperationWriteMix;
#else
    Boolean will = operation == kAudioServerPlugInIOOperationReadInput || operation == kAudioServerPlugInIOOperationWriteMix;
#endif
    if (outWillDo != NULL) *outWillDo = will;
    if (outInPlace != NULL) *outInPlace = true;
    return kAudioHardwareNoError;
}

static OSStatus Mic_BeginIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client, UInt32 operation,
                                     UInt32 frames, const AudioServerPlugInIOCycleInfo *cycle) {
    (void)driver; (void)device; (void)client; (void)operation; (void)frames; (void)cycle;
    return kAudioHardwareNoError;
}

// **What is played in at a moment of the device's clock is what is recorded out at that
// moment.** Both are places in one ring, found by the sample time alone. What has been
// recorded is wiped as it is read: with nobody playing in -- the buddy not speaking, Spatiand
// not running -- the ring would otherwise give the last second of speech again each time the
// clock came round to it.
static OSStatus Mic_DoIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, AudioObjectID stream, UInt32 client,
                                  UInt32 operation, UInt32 frames, const AudioServerPlugInIOCycleInfo *cycle,
                                  void *mainBuffer, void *secondaryBuffer) {
    (void)client; (void)secondaryBuffer;
    if (driver != gDriver || device != kObject_Device) return kAudioHardwareBadObjectError;
#ifdef SPATIAND_SPEAKERS
    // What is played in is kept nowhere.
    (void)stream; (void)operation; (void)frames; (void)cycle; (void)mainBuffer;
#else
    if (cycle == NULL || mainBuffer == NULL) return kAudioHardwareNoError;
    Float32 *samples = (Float32 *)mainBuffer;
    if (operation == kAudioServerPlugInIOOperationWriteMix && stream == kObject_Output) {
        Float64 at = cycle->mOutputTime.mSampleTime;
        UInt64 start = at > 0 ? (UInt64)at : 0;
        for (UInt32 i = 0; i < frames; i++) {
            UInt64 place = ((start + i) % kRingFrames) * kChannels;
            for (UInt32 c = 0; c < kChannels; c++) gRing[place + c] = samples[i * kChannels + c];
        }
    } else if (operation == kAudioServerPlugInIOOperationReadInput && stream == kObject_Input) {
        Float64 at = cycle->mInputTime.mSampleTime;
        UInt64 start = at > 0 ? (UInt64)at : 0;
        for (UInt32 i = 0; i < frames; i++) {
            UInt64 place = ((start + i) % kRingFrames) * kChannels;
            for (UInt32 c = 0; c < kChannels; c++) {
                samples[i * kChannels + c] = gRing[place + c];
                gRing[place + c] = 0;
            }
        }
    }
#endif
    return kAudioHardwareNoError;
}

static OSStatus Mic_EndIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client, UInt32 operation,
                                   UInt32 frames, const AudioServerPlugInIOCycleInfo *cycle) {
    (void)driver; (void)device; (void)client; (void)operation; (void)frames; (void)cycle;
    return kAudioHardwareNoError;
}

static AudioServerPlugInDriverInterface gInterface = {
    NULL,
    Mic_QueryInterface,
    Mic_AddRef,
    Mic_Release,
    Mic_Initialize,
    Mic_CreateDevice,
    Mic_DestroyDevice,
    Mic_AddDeviceClient,
    Mic_RemoveDeviceClient,
    Mic_PerformDeviceConfigurationChange,
    Mic_AbortDeviceConfigurationChange,
    Mic_HasProperty,
    Mic_IsPropertySettable,
    Mic_GetPropertyDataSize,
    Mic_GetPropertyData,
    Mic_SetPropertyData,
    Mic_StartIO,
    Mic_StopIO,
    Mic_GetZeroTimeStamp,
    Mic_WillDoIOOperation,
    Mic_BeginIOOperation,
    Mic_DoIOOperation,
    Mic_EndIOOperation,
};

// What coreaudiod calls to get the driver: named in Info.plist's CFPlugInFactories.
#ifdef SPATIAND_SPEAKERS
#define SpatiandMicrophone_Create SpatiandSpeakers_Create
#endif
void *SpatiandMicrophone_Create(CFAllocatorRef allocator, CFUUIDRef requestedType) {
    (void)allocator;
    if (requestedType == NULL || !CFEqual(requestedType, kAudioServerPlugInTypeUUID)) return NULL;
    return gDriver;
}
