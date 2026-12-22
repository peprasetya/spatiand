package id.prasetya.spatiand;

import android.content.Context;
import android.media.AudioManager;
import android.media.AudioRecordingConfiguration;

import java.util.List;

/**
 * Whether another application is recording from the microphone, for the room's assistant not
 * to listen meanwhile (crates/spatiand/src/assist.rs). The owner, 2026-12-19: "It only hear,
 * even call pal name, when no app actively (not muted) using mic."
 *
 * Android tells of every recording that begins, ends or changes (AudioRecordingCallback): no
 * looking again and again. Of two applications recording at once it gives the microphone to
 * one and silence to the other, and says which (isClientSilenced): one that is silenced is
 * not using it. The room's own recordings are known by their audio sessions (Native.micOurs);
 * of those, the room counts dictation's, a host's and a page's itself (assist.rs, MicTaken).
 * Whose the other recording is Android does not tell an ordinary application, so no name is
 * given.
 *
 * Not seen from here: a mute inside the other application that goes on recording.
 */
final class MicUse {
    private MicUse() {}

    private static boolean watching;

    /** Start telling the room, once; how it is now goes at once. On the main thread. */
    static void watch(Context context) {
        if (watching) return;
        AudioManager audio = (AudioManager) context.getApplicationContext().getSystemService(Context.AUDIO_SERVICE);
        if (audio == null) return;
        watching = true;
        // (A null handler: called on the main thread.)
        audio.registerAudioRecordingCallback(new AudioManager.AudioRecordingCallback() {
            @Override
            public void onRecordingConfigChanged(List<AudioRecordingConfiguration> configs) {
                hand(configs);
            }
        }, null);
        hand(audio.getActiveRecordingConfigurations());
    }

    private static void hand(List<AudioRecordingConfiguration> configs) {
        boolean inUse = false;
        if (configs != null) {
            for (AudioRecordingConfiguration config : configs) {
                if (Native.micOurs(config.getClientAudioSessionId())) continue;
                if (config.isClientSilenced()) continue;
                inUse = true;
            }
        }
        Native.micUse(inUse);
    }
}
