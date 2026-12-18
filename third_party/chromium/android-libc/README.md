# Chromium's Linux browser on Android's libc

SpatiMesh on Android is the Deck's: Chromium's Linux browser, with Cromite's patches and ours
(`../patches/`), built for Android's libc and carried in Spatiand's APK beside its other programs,
a Wayland window of the room like them (docs/spatimesh.md, "SpatiMesh for Android"). These are
the changes that build needs and the Deck's does not, applied after ours, with `patch -p1 -F 3`
(some reach into dependencies that are repositories of their own), and only for
`CHROMIUM_TARGET=android`.

**`termux/`** is termux-packages' `x11-packages/chromium-host-tools/cr-patches` at commit 850336c
(2026-12-01; the folder last changed in 0c77239), made for Chromium 158.0.8127.88, as they are: Termux
had no set for 159 when SpatiMesh moved to it (2026-12-09), and 158's applies to 159 without a reject
(against 157's, only `2102` and `2103` changed; `7007` is in since 157, whose `ValueCounter` needs it). Termux builds the same thing, Chromium's Linux
code with `--target=aarch64-linux-android24`. Their macro, `__TERMUX__`, is kept, so that a newer set
can be taken without editing it; here it means built for Android's libc. Licensed as Chromium is
(termux-packages' LICENSE.md: a package's patches carry the package's licence).

Not taken, and why:

| Theirs | Why not |
|---|---|
| 0007 compiler: no ELF CREL | 153's line differs: ours is `0001-no-elf-crel.patch` |
| 0008 tools: no CFI | 153's library loader has no `cfi_unchecked_callee` yet |
| 1019 a dummy HID service | 157 has an Android branch there and 153 none, so with fuzz it went in the wrong place: ours is `0008-dummy-hid-service.patch` |
| 1009 no Google API warnings | Cromite already takes it out |
| 1022, 2026 HEVC in the bundled FFmpeg | SpatiMesh decodes with Spatiand's FFmpeg (patch 0003) |
| 2020 dav1d's configuration | dav1d is not built (the owner's choice: AV1 on the GPU only) |
| 2025 OpenXR without `secure_getenv` | Cromite builds no OpenXR |

Of those taken, 48 apply to 153 as they are and 22 with fuzz. **Worth knowing about two of them:**
1001/1004 turn Chromium's sandbox off (Android lets no program make namespaces; a sandbox of
seccomp alone is still to do), and 1005 gives Chromium no DNS settings of the system's -- names are
then looked up by Android's own resolver -- and, where nameservers are asked for, Google's 8.8.8.8.

**`deps.sh`** builds what Chromium's Linux code takes from the system and Android's libc has not
got, as termux-packages builds them: NSPR 4.40 and NSS 3.133 (shared), libdbus 1.16.4 (static),
and libffi 3.8.0 (Wayland's) and SQLite 3.54.1 (NSS's database), shared as libffi.so and
libsqlite3.so, the names an APK carries. libffi keeps its own symbol versions: what Chromium's
libwayland asks for is `LIBFFI_BASE_8.0`, which 3.8.0 still gives, beside the newer nodes it adds
(`LIBFFI_BASE_8.1`, `_CALL_PLAN_8.4/8.5`, `_INT128_8.3`). They are built with the NDK
`android/ndk.sh` names (r30), as are the unwinder, the atomics and `llvm-strip` that build.sh takes
from it; Chromium itself compiles with its own clang and its own NDK's headers and libc++
(`third_party/android_toolchain`). deps.sh rebuilds all of them when that NDK or a version in it
changes. xkbcommon is the compositor's (android/xkbcommon). `deps-patches/` are Termux's for them (packages/libnspr,
libnss). With them the Deck's code for certificates and D-Bus is built as it is.

**Ours**, after Termux's:

| | |
|---|---|
| 0001 | No ELF CREL relocations (Termux's 0007, on 153's line). |
| 0002 | Wayland's clipboard without D-Bus (no longer needed now D-Bus is built, and harmless): there is no portal, and files go between windows by their paths alone. |
| 0003 | `__TERMUX__` defined for what runs on Android (`spatiand_android_libc = true`), not for the programs the build itself runs: Termux's own build defines it, Chromium's does not. |
| 0004 | Chromium's own fontconfig without gettext, glibc's `random_r` or libuuid (it only reads `.uuid` files), and its own expat, which a Linux build takes from the system: Android's libc has neither (Termux has both in its prefix). |
| 0005 | SwiftShader without Wayland surfaces of its own: it draws only off screen here, and a Linux build finds Wayland's headers in the system's. |
| 0006 | V8's stack traces without `backtrace()`: Android's libc has it from API 33, and this builds for 24, as Termux's changes are written for (Termux brings libandroid-execinfo). |
| 0007 | minigbm without Android's system properties (`cutils/`, the platform's, not the NDK's), as Termux's 2013 does for its log. |
| 0008 | A dummy HID service, Termux's 1019 placed for 153: no HID devices without udev. |
| 0009 | The Linux notifications bridge depends on `//components/dbus`, whose headers it includes: without GTK and GLib nothing else brings their path to it. |
| 0010 | Its resources (`.pak`, ICU's data, V8's snapshot, the locales) from `SPATIMESH_ASSETS` when set: in the APK the program is in the library folder, which holds `lib*.so` alone, and the app unpacks the rest into its files (`run-android.sh` sets it). |
| 0011 | libc++ linked in whole (`-static-libstdc++`), for Android's processor only: the APK carries no `libc++_shared.so` (Spatiand's other programs link what little they use of it statically), and the program needs Chromium's NDK's libc++ (LLVM 21, `std::__hash_memory`), which r28c's (LLVM 19) had not got; r30's is LLVM 21 too, so carrying r30's `libc++_shared.so` instead may now work, but that is not tried, and the patch stays until it has been on the phone. The build's own programs link the build machine's libstdc++, which has no static one. |
| 0012 | Sound and the microphone through Spatiand's room (`media/audio/spatiand`): each stream to `$XDG_RUNTIME_DIR/spatiand-sound` under its tab's window's sink name, the microphone from `spatiand-mic`. Android has no PulseAudio to play into the room's sinks as the Deck does. |
| 0013 | Chromium's seccomp sandbox without namespaces: Termux's 1001 forces `--no-sandbox`, taken out for `chrome`; the zygote starts without a first layer, which Android lets no app have; bionic's ways allowed as for Chrome on Android (not its baseline, which leaves files to SELinux); the main thread's stack asked before the sandbox (`base/spatiand_main_thread_stack.cc`), as bionic reads `/proc/self/stat` for it on every call. |
| 0014 | The GPU draws off screen and each frame goes to the room as shared memory (Ozone's readback surface, which upstream uses for software GL): Android's EGL and Vulkan make no Wayland surfaces. Since 0021 only where the room takes no hardware buffers. With `angle_use_custom_libvulkan = false` (build.sh) ANGLE takes Android's Vulkan loader, which reaches the GPU's driver. |
| 0015 | Video decoded by Android's hardware decoders: the GPU process's media client is Spatiand's (`media/mojo/services/spatiand_media_codec_video_decoder.cc`, MediaCodec through the NDK) in place of the stub a Linux build without VA-API has; pictures copied into frames of memory (kept on the GPU since 0028, where it can); "video_decoder" in `mojo_media_services` and `AcceleratedVideoDecoder` on by default, as with VA-API. |
| 0016 | The GPU process sandboxed: the filter put on every thread at once (TSYNC), as Android's GPU drivers have started threads by then; the broker given the kgsl device, binder, the vendor's and system's libraries and settings, the driver's shader cache and sysfs; binder opened before the sandbox; Android's shared memory (`/dev/ashmem` and `/dev/ashmem<boot_id>`, with the boot id), in which the codec service takes MediaCodec's input: without it no decoder started and every film was decoded in software (2026-11-17); what SELinux hides among open files not taken for a directory; mremap, msync, getcpu, membarrier, rt_sigtimedwait and set_tid_address allowed, as on Chrome for Android. |
| 0017 | Ten-bit video (HEVC Main 10, VP9 profile 2) on the hardware decoders too, asked for as P010, with the stream's colour space and HDR metadata. |
| 0018 | The crash handler as `libspatimesh_crashpad.so`, in the APK's library folder beside the browser (`build.sh` package, `android/build.sh`): crashes leave minidumps in `Crash Reports` as on the Deck. |
| 0019 | (Gone, 2026-11-27: the chooser is every system's now, `../patches/0034`.) |
| 0020 | Frames read back for the room as RGBA, into a pixel buffer kept from frame to frame, red and blue swapped by libyuv: asked for BGRA, ANGLE on Vulkan converted one pixel at a time (190 ms a frame for a large window, five frames a second). Only where the room takes no hardware buffers (0021). |
| 0021 | Frames to the room in Android hardware buffers: each copied on the GPU into one, the buffer sent once through a socket that stands as a dmabuf's file under Spatiand's own modifier (`0xf500000000000001`), which the room's EGL turns back into the buffer (`android/eglshim`). ANGLE takes such buffers as EGLImages (`third_party/angle`, `linux/AHardwareBufferImageSiblingVkSpatiand`; the patch carries ANGLE's part, a repository of its own, after Chromium's); the allocator's mapper is loaded before the GPU sandbox; a frame goes once its fence has signalled (at once with its fence since 0024); frames in flight keep their places through a resize. |
| 0022 | The GPU process asks its own path before the sandbox: Dawn's information, two minutes after it starts, asked it of `/proc/self/exe`, which the broker does not read, and the process ended. |
| 0023 | No D-Bus: connecting to the system or session bus fails at once, and calls without a bus are not logged (libdbus looked for a bus under the path it was built in). |
| 0024 | Frames sent to the room at once, each frame's fence (`EGL_ANDROID_native_fence_sync`) sent just before down the socket its buffer came through, which the room keeps and its GPU waits on (`android/eglshim`, `explicit_sync.rs`): looked at on the GPU main thread, the fence waited behind tile raster. Chromium's Wayland host knows only `wp_linux_drm_syncobj_v1` for fences, which needs DRM. |
| 0025 | Bluetooth through the Spatiand app: the adapter on Android's libc is Android's Bluetooth LE, reached through `android/src/id/prasetya/spatiand/BluetoothBridge.java` (an abstract socket, `spatiand-bluetooth`, one JSON object a line), where Linux's is BlueZ on D-Bus (`device/bluetooth/spatiand`). Scanning, GATT connections, services, characteristics, descriptors, notifications: what Web Bluetooth asks for. |
| 0026 | What Chromium 157 changed under the patches above: `gfx::FrameData` is moved, not copied (the frames to the room, 0021 and 0024), and ANGLE's `DeriveCreateInfoPNext` takes the intended format before the actual one (0021's sibling). |
| 0027 | Qualcomm's Vulkan driver before 512.616 (the Beam Pro's Adreno 710: 512.615) draws a render pass of several draws wrongly when the first draw does not reach every column it splits the pass into: later draws in such a column land at the first column's place or over old memory, and pages showed other tiles' content under their headers. ANGLE draws over the whole render area before a pass's second draw, blended to change nothing, for that driver alone (`drawWholeRenderAreaBeforeSecondDraw`). Found by dumping each tile after every render pass (2026-11-14); pages then equal software raster's, for 5 to 9 per cent of the frame rate, measured headless. A cheaper form (one shader touching each column with a few pixels) is the next step. |
| 0028 | Video pictures kept on the GPU: the hardware decoders (0015) draw into an `AImageReader`'s Android hardware buffers (`AIMAGE_FORMAT_PRIVATE`, the GPU's own YUV layout), each made a shared image (`gpu/command_buffer/service/shared_image/spatiand_hardware_buffer_image_backing.cc`: an external texture bound to an EGLImage of the buffer, the decoder's fence waited on by the GPU) that the compositor samples as it is, and given back to the decoder when its frame is let go, as the Deck's VA-API pictures stay on its GPU. Pictures drawn into the reader one at a time, 24 of them (the renderer's cap); copied out as before where a reader cannot be had. ANGLE's part (after Chromium's, as in 0021): such buffers sampled through a Y'CbCr conversion with their external format (`AHardwareBufferImageSiblingVkSpatiand`, `vk_cache_utils.cpp`). The sandbox's part is in 0016. On the Beam Pro, 1080p60 HEVC: 45 frames a second and 150 dropped before, 59 and 2 to 9 dropped after (2026-11-17). |
| 0029 | What Chromium 159 changed that Android's libc cannot build as it is: `page_state_serialization.cc` checks its referenced files with a pointer to `std::optional<std::u16string>::has_value` as `std::ranges::all_of`'s predicate; in the NDK's libc++ `has_value` is a member of a base class of optional's, and such a pointer is no predicate over optionals. A lambda asks each one instead. |
| 0030 | Dawn takes the system's Vulkan by Android's name, `libvulkan.so`, where the libc is Android's (`__ANDROID__`): Chromium's Linux code built for it is not Dawn's "Android", so Dawn asked for `libvulkan.so.1`, which Android has not got, and found no adapter (159.0.8154.58, 2026-12-09). In Dawn, a repository of its own. |
| 0031 | The GPU sandbox's broker lets a directory opened with a slash at the end of its name through, its client taking the slash off for an `O_DIRECTORY` open (`__TERMUX__` only). Qualcomm's Vulkan driver asks for the gralloc mapper in every instance, and Android's HIDL finds a passthrough HAL by opening `/odm/lib64/hw/`, `/vendor/lib64/hw/`, which the broker refused for the slash though `/odm/` and `/vendor/` are allowed (gralloc0's fallback needs `realpath`, which the sandbox refuses too): Dawn's `vkCreateInstance` in the GPU process failed every time, ANGLE's working only as it is made before the sandbox. With 0030 and this, chrome://gpu lists Dawn's Vulkan adapter (Adreno 710), the GPU process still sandboxed (2026-12-09). WebGPU still gives pages no adapter here: Chromium's Linux rule takes Dawn's Vulkan only with Vulkan-GL interop, which entry 186 of its software rendering list turns off for Qualcomm, and a headless run never sets it -- to be looked at in the room. |
| 0032 | WebGPU on Android's GPU drivers through Chromium's Vulkan-GL interop, as on the Deck (`__TERMUX__` only). Chromium's Linux rule takes Dawn's Vulkan only with the interop, and every step of it was shut on the Beam Pro: entry 186 of the software rendering list turns it off but for named drivers (an exception now for ANGLE on Qualcomm's Adreno Vulkan driver, matched by its GL renderer, as Chromium sees no PCI vendor here); Chromium's own Vulkan, which the interop needs, was refused on a Linux build without X11 (`gl_switches.cc`), asked for `libvulkan.so.1` and required dmabuf memory, which Adreno has not got (optional here). And the interop shares semaphores between Chromium's Vulkan, ANGLE and Dawn as opaque files, which Adreno cannot make or take at all, only sync files: Dawn's semaphores are sync files here, as on Android and ChromeOS (`third_party/dawn`, a repository of its own); the GL side waits on them and makes its own through `EGL_ANDROID_native_fence_sync`, a GL semaphore with no payload doing ANGLE's queue release or acquire and layout as a signalled or waited one does (`third_party/angle`, its own repository; both after Chromium's part); Chromium's first hand-over to GL exports a sync file after its submit; nothing is pooled for reuse. On the phone as a room window (2026-12-11): adapter `qualcomm`/`adreno-7xx`, a cleared canvas read back as [51,102,153,255], a buffer round trip, a WebGPU triangle in a page at 58 frames a second for a minute; chrome://gpu "WebGPU interop: Hardware accelerated", the GPU process sandboxed, WebGL and MediaCodec video as before. |
| 0033 | Chromium 160 calls C++ from Rust through Crubit (the network service's ORB sniffers, base, url), whose bindings of the C++ standard library assert the in-tree libc++: here they are made from the NDK's libc++ headers (LLVM's libc++ too; its `std::optional` is in `<optional>` itself). Built 2026-12-18; not yet run on the phone with ORB in use. |
