//  HostEncoder.swift — a window's pictures, as HEVC for a session to decode.
//
//  VideoToolbox's hardware encoder, set up for a picture that is looked at and typed into: no
//  reordering, so a picture leaves as soon as it is made, and a keyframe only when one is asked
//  for (a window that is not changing sends nothing, and a session that arrives late has to be
//  able to ask). What comes out is length-prefixed, as MP4 wants it; the link carries Annex B,
//  with the parameter sets in front of every keyframe, so this puts it back the way it travels.

import CoreMedia
import Foundation
import os
import VideoToolbox

final class HostEncoder {
    let width: Int
    let height: Int
    private var session: VTCompressionSession?
    /// One finished picture: Annex B bytes, whether it is a keyframe, and its time in microseconds.
    private let output: (Data, Bool, UInt64) -> Void
    /// Let go of: nothing more is encoded or given out. See `invalidate`.
    private let retired = OSAllocatedUnfairLock(initialState: false)

    /// What it was last told it may use, kbit/s: the window's share of the host's limit.
    private(set) var kbit: Int

    /// `fps` is the rate its pictures are expected at, which the rate control divides the bit
    /// rate by: the device's display's, or the owner's limit where that is lower.
    init?(width: Int, height: Int, kbit: Int, fps: Int = 60, output: @escaping (Data, Bool, UInt64) -> Void) {
        self.kbit = kbit
        self.width = width
        self.height = height
        self.output = output
        var made: VTCompressionSession?
        let status = VTCompressionSessionCreate(
            allocator: nil, width: Int32(width), height: Int32(height), codecType: kCMVideoCodecType_HEVC,
            encoderSpecification: [kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder: true] as CFDictionary,
            imageBufferAttributes: nil, compressedDataAllocator: nil, outputCallback: nil, refcon: nil,
            compressionSessionOut: &made)
        guard status == noErr, let made else { return nil }
        session = made
        func set(_ key: CFString, _ value: Any) { VTSessionSetProperty(made, key: key, value: value as CFTypeRef) }
        set(kVTCompressionPropertyKey_RealTime, true)
        set(kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_HEVC_Main_AutoLevel)
        set(kVTCompressionPropertyKey_AllowFrameReordering, false)
        set(kVTCompressionPropertyKey_MaxKeyFrameInterval, 100_000)
        set(kVTCompressionPropertyKey_ExpectedFrameRate, fps)
        VTCompressionSessionPrepareToEncodeFrames(made)
        setBitrate(kbit)
    }

    deinit { invalidate() }

    /// Let go of it without waiting. Nothing it finishes from now on is given out, and VideoToolbox is
    /// told to stop on a thread of its own: its invalidate waits on the encoder's service, and on
    /// 2026-11-04 that never answered -- inside the window's lock, which the main thread then waited
    /// for, so the whole app stopped, its menu, Quit and SIGTERM with it.
    func invalidate() {
        let first = retired.withLock { was -> Bool in
            defer { was = true }
            return !was
        }
        guard first, let session else { return }
        DispatchQueue.global(qos: .utility).async {
            VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: .invalid)
            VTCompressionSessionInvalidate(session)
        }
    }

    /// The rate its pictures are expected at from now on.
    func setRate(_ fps: Int) {
        guard let session, !retired.withLock({ $0 }) else { return }
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_ExpectedFrameRate, value: fps as CFTypeRef)
    }

    /// What this window may use, in kbit/s, with room for a burst of a quarter of a second's worth.
    func setBitrate(_ kbit: Int) {
        guard let session, !retired.withLock({ $0 }) else { return }
        self.kbit = kbit
        let bits = max(500, kbit) * 1000
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AverageBitRate, value: bits as CFTypeRef)
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_DataRateLimits,
                             value: [bits / 8 / 4, 0.25] as CFArray)
    }

    func encode(_ pixels: CVPixelBuffer, microseconds: UInt64, key: Bool) {
        guard let session, !retired.withLock({ $0 }) else { return }
        let time = CMTime(value: CMTimeValue(microseconds), timescale: 1_000_000)
        let options: CFDictionary? = key ? [kVTEncodeFrameOptionKey_ForceKeyFrame: true] as CFDictionary : nil
        VTCompressionSessionEncodeFrame(session, imageBuffer: pixels, presentationTimeStamp: time, duration: .invalid,
                                        frameProperties: options, infoFlagsOut: nil) { [output, retired] status, _, sample in
            // One finished after it was let go would be a picture of the old size after the new.
            guard status == noErr, !retired.withLock({ $0 }), let sample, let (data, keyframe) = Self.annexB(sample) else { return }
            output(data, keyframe, microseconds)
        }
    }

    /// A finished sample as Annex B, and whether it is a keyframe.
    private static func annexB(_ sample: CMSampleBuffer) -> (Data, Bool)? {
        guard let block = CMSampleBufferGetDataBuffer(sample), let format = CMSampleBufferGetFormatDescription(sample) else { return nil }
        var keyframe = true
        if let list = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[CFString: Any]],
           let first = list.first, first[kCMSampleAttachmentKey_NotSync] as? Bool == true {
            keyframe = false
        }
        var out = Data()
        let start = Data([0, 0, 0, 1])
        if keyframe {
            var count = 0
            CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(format, parameterSetIndex: 0, parameterSetPointerOut: nil,
                                                               parameterSetSizeOut: nil, parameterSetCountOut: &count, nalUnitHeaderLengthOut: nil)
            for i in 0..<count {
                var pointer: UnsafePointer<UInt8>?
                var size = 0
                if CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(format, parameterSetIndex: i, parameterSetPointerOut: &pointer,
                                                                      parameterSetSizeOut: &size, parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil) == noErr,
                   let pointer {
                    out.append(start)
                    out.append(pointer, count: size)
                }
            }
        }
        var length = 0
        var base: UnsafeMutablePointer<CChar>?
        guard CMBlockBufferGetDataPointer(block, atOffset: 0, lengthAtOffsetOut: nil, totalLengthOut: &length, dataPointerOut: &base) == noErr,
              let base else { return nil }
        var offset = 0
        while offset + 4 <= length {
            var n: UInt32 = 0
            memcpy(&n, base + offset, 4)
            let size = Int(UInt32(bigEndian: n))
            offset += 4
            guard size > 0, offset + size <= length else { break }
            out.append(start)
            out.append(Data(bytes: base + offset, count: size))
            offset += size
        }
        return out.isEmpty ? nil : (out, keyframe)
    }
}
