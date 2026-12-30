// The link to a Spatiand host, for the Mac app's windows on this Mac when there are no glasses,
// and this Mac as a host. See crates/spatiand-mac-core. The room in the glasses is the Deck's
// compositor: spatiand_mac.h.
//
// Everything crosses as JSON text except pictures and sound, which cross as bytes. Callbacks
// arrive on threads of the core's own: copy what you need and return, and never call back into
// the core from inside one with anything that waits.
#ifndef SPATIAND_CORE_H
#define SPATIAND_CORE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct sp_core sp_core;

// One JSON object per call. Either {"host": <what the host said>} (a HostMessage as serde writes
// it, with each application's icon as a base64 string) or {"core": {...}} for what the core
// itself has to say: "connected", "disconnected", "proving", "paired", "pair_failed".
typedef void (*sp_event_fn)(void *user, const char *json);

// One whole picture for one window. `codec`: 0 H.264, 1 HEVC, 2 AV1. The bytes are an
// Annex B access unit, parameter sets included on a keyframe.
typedef void (*sp_video_fn)(void *user, uint16_t window, int32_t codec, int32_t keyframe,
                            uint64_t captured_us, const uint8_t *data, size_t length);

// Sound from one application: signed 16-bit little-endian, interleaved, 48 kHz.
typedef void (*sp_audio_fn)(void *user, const char *app, uint16_t channels, const uint8_t *pcm,
                            size_t length);

// Start the core. `identity_dir` holds this computer's certificate and key, made if absent.
sp_core *sp_start(const char *identity_dir, void *user, sp_event_fn on_event,
                  sp_video_fn on_video, sp_audio_fn on_audio);

// This computer's fingerprint, in full. Free with sp_free_string.
char *sp_fingerprint(sp_core *core);

// Pair with a host that is waiting to be paired with, proving `code`: the six digits the host
// shows, as the person typed them here. Never sent; see crates/spatiand-stream/src/pairing.rs.
// Reports through events: "proving" once connected, then "paired" (both ends proved the code)
// or "pair_failed" with why.
void sp_pair(sp_core *core, const char *address, const char *code);

// Open a session with a paired host. `fingerprint` is the host's, in full hex.
void sp_connect(sp_core *core, const char *address, const char *fingerprint);

// Say something to the host: a ClientMessage as JSON. Ignored with no session.
void sp_say(sp_core *core, const char *json);

// Leave the session, keeping the host's applications running.
void sp_disconnect(sp_core *core);

void sp_free_string(char *string);
void sp_stop(sp_core *core);

// ---- the Mac as a host. See crates/spatiand-mac-core/src/host.rs. ----

typedef struct HostCore sp_host;

// What the app hears, as one JSON object per call: {"joined": {who, short, address, known}},
// {"said": <a ClientMessage as serde writes it, bytes as base64>}, {"left": {refused}}, and
// while pairing {"pairing": {"paired": short}}, {"pairing": {"wrong": {who, left}}} or
// {"pairing": {"locked": true}} (three wrong codes closed it).
// {"link": {"id", "url", "app", "why"}} is a link that went to the device (sp_host_open_link) and is
// to be opened on this Mac after all: "why" is "asked" (from the device: "Open link on computer", or
// it could not open it) or "unheard" (the session has left, and never said that it had it; said
// after its "left"). Each is said once. What a session says of links is not under "said".
// Start listening on `port` with the identity in `identity_dir`. NULL if it could not.
sp_host *sp_host_start(const char *identity_dir, uint16_t port, void *user, sp_event_fn on_event);
// Stop and free: a device in session is told that this host is being stopped (HostMessage::Stopping)
// and given a moment to hang up, which this waits for, two seconds at most (at once with none).
// `on_event` is not called again from the moment this is called, nor is one call still running.
void sp_host_stop(sp_host *host);
// This host's fingerprint, in full. Free with sp_free_string.
char *sp_host_fingerprint(sp_host *host);
// Say something to the session: a HostMessage as JSON (bytes as base64).
void sp_host_say(sp_host *host, const char *json);

// Spatiand's applications' settings, kept the same as a session's (crates/spatiand-sync), on
// each of the app's two links by its number, each its own: this Mac's link to a host it connects
// to, and a session's link to this Mac's host. A link opens with the manifest said by the end that
// speaks first (`sp_settings_hello_on`; `sp_settings_linked` where the other end does), and ends
// with `sp_settings_unlinked`. A ConfigSync the other end said, as JSON, in; the JSON array of
// ConfigSyncs to say back, out. `sp_settings_changed_on` is what changed here since last said on
// that link: whole the first time, then only what changed. Returns are freed with
// `sp_settings_free`.
#define SP_SETTINGS_TO_A_HOST 1
#define SP_SETTINGS_FROM_A_SESSION 2
char *sp_settings_said_on(uint32_t link, const char *json);
char *sp_settings_changed_on(uint32_t link);
char *sp_settings_hello_on(uint32_t link);
void sp_settings_linked(uint32_t link);
void sp_settings_unlinked(uint32_t link);
void sp_settings_free(char *text);
// The owner's devices (crates/spatiand-sync, roster): the list as JSON, freed with
// `sp_settings_free`; what this Mac knows of one; taking one off every machine's list; and the
// command line's `--devices`, `--forget-device`, `--settings-bin`, `--restore-settings`.
char *sp_roster_json(void);
void sp_roster_note(const char *fp, const char *name, const char *address, int own);
void sp_roster_note_host(const char *fp, const char *name, const char *machine, uint16_t port);
// The owner has just paired this Mac with this host: on the list again even if it was removed.
void sp_roster_pair(const char *fp, const char *name, const char *address);
int sp_roster_remove(const char *fp);
int sp_roster_command_line(const char *json);
// One picture of one window: an Annex B access unit, parameter sets first on a keyframe.
void sp_host_video(sp_host *host, uint16_t window, int32_t keyframe, uint64_t captured_us,
                   const uint8_t *data, size_t length);
// A little of one application's sound: signed 16-bit little-endian, interleaved, 48 kHz.
void sp_host_audio(sp_host *host, const char *app, uint16_t channels, const uint8_t *data, size_t length);
// The buddy's microphone, which a session sends while this host has said
// {"Microphone": {"wanted": true}}: `coding` 0 with samples (signed 16-bit little-endian,
// interleaved) or 1 with one whole Opus packet, at `rate` Hz and `channels` wide; `data` NULL
// when the session stops sending. On a thread of the core's own: copy and return. One hearer
// for the process; NULL for none.
typedef void (*sp_voice_fn)(void *user, int32_t coding, uint32_t rate, uint16_t channels,
                            const uint8_t *data, size_t length);
void sp_host_on_voice(void *user, sp_voice_fn heard);
// How this host's limit is shared between the windows it is sending, as the Linux host shares
// its own (crates/spatiand-stream/src/budget.rs): `count` windows of widths[i] by heights[i]
// pixels, `focused` the index of the one with the session's keys or -1; shares[i] is each one's
// kbit/s. And whether a stream at `current` kbit/s is worth moving to `wanted` (1) or not (0).
void sp_host_shares(uint32_t ceiling_kbit, const uint32_t *widths, const uint32_t *heights,
                    size_t count, int32_t focused, uint32_t *shares);
int32_t sp_host_share_worth_changing(uint32_t current, uint32_t wanted);
// How many clicks a press of the mouse is, 2 for a double click's second: `count` and `last_ms` the
// press before's (0 with none), `now_ms` this one's, by the device's clock; `dx`, `dy` how far apart
// they are, in points.
uint32_t sp_host_clicks(uint32_t count, uint32_t last_ms, uint32_t now_ms, double dx, double dy);
// How many datagrams have come from the session so far, of any kind, 0 with nobody in: one a second at
// least while its link is there, so that a count standing still says the device is out of reach. From
// any thread.
uint64_t sp_host_heard(sp_host *host);
// An application on this Mac asks for a link to be opened (crates/spatiand-mac-core/src/links.rs):
// 1 if it was sent to the device, where SpatiMesh opens it: nothing more is to be done with it, but
// it may come back as {"link": ...}, above. 0 if it stays: the app opens it on this Mac, and `why`
// (NULL if it is not wanted) is why, one line without the link; free with sp_free_string. With no
// host (NULL), no device or anything wrong with the call it is 0. `app` is what the device knows the
// asking application's windows by, the "app" of {"Opened": ...}, for "Open link on computer" in their
// menu; empty or NULL for one that is not known. `asker` is what is known of it, SP_LINK_* together;
// whether that is enough is decided here. Decided at once, from any thread. Never log a link whole.
#define SP_LINK_SHOWN 1u    // a window of its is shown on the device, by itself or on a screen shown there
#define SP_LINK_LAUNCHED 2u // the device started it
#define SP_LINK_OURS 4u     // it is Spatiand on this Mac: the app, its room, or a program of its
int32_t sp_host_open_link(sp_host *host, const char *url, const char *app, uint32_t asker, char **why);
// A link as it may be written in a log: its scheme and host, or its scheme alone. Free with
// sp_free_string.
char *sp_link_for_log(const char *url);
// Let a device that has never been here pair, or stop. Opening returns the fresh six-digit code
// to show at this Mac (and nowhere else; it is never sent): the device's user types it, and a
// device that proves it is paired with nobody asked. Free with sp_free_string. Closing returns
// NULL.
char *sp_host_open_pairing(sp_host *host, int32_t open);
void sp_host_trust(sp_host *host, const char *fingerprint);

// ---- SpatiKey's service on this Mac. See crates/spatiand-mac-core/src/key.rs and docs/spatikey.md. ----
//
// It answers SpatiKey, SpatiMesh, the browsers and the room on its local socket, and paired
// devices on the same network. What only the app can do it asks through `ask`, from its own
// threads: copy the JSON and return at once, do the work elsewhere, and answer each question
// once with sp_key_answer(id, json). A question not answered in time is given up on (120 s for a
// finger, 180 s for the owner, 10 s otherwise), and a late answer is dropped.
enum {
    SP_KEY_UNLOCK = 1,    // {reason, blob, wrapped, linger}: Touch ID, then {"vk": base64}
    SP_KEY_ENROLL = 2,    // {vk}: a new Secure Enclave key and the vault key wrapped to it: {public, blob, wrapped}
    SP_KEY_CAN_TOUCH = 3, // {}: whether Touch ID could be used now, asking nobody: {"ok": bool}
    SP_KEY_ALLOW = 4,     // {name, fp, code}: the owner's yes or no to a device: {"allow": bool}
    SP_KEY_MAKE = 5,      // {}: a new Secure Enclave key, nothing wrapped to it yet: {public, blob}
                          // (asking another device that opens the vault to add this Mac)
};
// Unlock, enroll and make answer {"error": code, "message": text} when they cannot; code is "denied",
// "touch_id_unavailable", "fingerprints_changed", "timeout" or "failed".
typedef void (*sp_key_ask_fn)(void *user, uint64_t id, int32_t what, const char *json);

// Start the service, once. `identity_dir` holds this Mac's link certificate (made if absent),
// `device_name` is what devices and cards call this Mac. 1 when it is serving, 0 if it could not.
int32_t sp_key_start(const char *identity_dir, const char *device_name, void *user, sp_key_ask_fn ask);
// The answer to question `id`, as JSON.
void sp_key_answer(uint64_t id, const char *json);
// Stop: nothing more is asked, every question waiting is refused, the socket goes.
void sp_key_stop(void);

#ifdef __cplusplus
}
#endif

#endif
