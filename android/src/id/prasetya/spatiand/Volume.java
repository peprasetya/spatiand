package id.prasetya.spatiand;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.media.AudioManager;

/**
 * The phone's media volume, for the room to show when it changes (crates/spatiand/src/
 * volume_shown.rs): the phone's own buttons turn it, and Android's own panel for it comes up on
 * the phone's screen, which is in the buddy's hand and not where they are looking.
 *
 * Android says the volume changed with VOLUME_CHANGED_ACTION and that a stream was muted or
 * unmuted with STREAM_MUTE_CHANGED_ACTION: neither is in the public SDK by name, both are what
 * AudioManager has sent since Android 6 and what every volume panel listens to. Each names its
 * stream; only the media stream's is the room's sound. What is handed over is read from
 * AudioManager at that moment, never taken from the intent, so one sent by anything else can
 * only make the room read the truth again.
 *
 * Heard on the application's context for the life of the process, as the battery is.
 */
final class Volume {
    private Volume() {}

    private static final String CHANGED = "android.media.VOLUME_CHANGED_ACTION";
    private static final String MUTE_CHANGED = "android.media.STREAM_MUTE_CHANGED_ACTION";
    private static final String STREAM = "android.media.EXTRA_VOLUME_STREAM_TYPE";

    private static final BroadcastReceiver changed = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            // One that names another stream (the ringer, an alarm) is not the room's sound;
            // one that names none is read anyway.
            int stream = intent.getIntExtra(STREAM, AudioManager.STREAM_MUSIC);
            if (stream != AudioManager.STREAM_MUSIC) return;
            hand(context);
        }
    };

    private static boolean watching;

    /** Start telling the room, once; the volume as it is now goes at once. On the main thread. */
    static void watch(Context context) {
        if (watching) return;
        watching = true;
        Context app = context.getApplicationContext();
        IntentFilter filter = new IntentFilter(CHANGED);
        filter.addAction(MUTE_CHANGED);
        app.registerReceiver(changed, filter, Context.RECEIVER_EXPORTED);
        // The first telling shows nothing in the room: it is what a later one is a change from.
        hand(app);
    }

    /**
     * Turn it as the phone's own buttons do: a step up (1) or down (-1), or the mute on or off (0).
     * Without Android's panel, which would come up on the phone; the room shows the change, heard
     * of as any other.
     */
    static void turn(Context context, int way) {
        AudioManager audio = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
        if (audio == null) return;
        audio.adjustStreamVolume(AudioManager.STREAM_MUSIC,
                way > 0 ? AudioManager.ADJUST_RAISE
                        : way < 0 ? AudioManager.ADJUST_LOWER : AudioManager.ADJUST_TOGGLE_MUTE, 0);
    }

    private static void hand(Context context) {
        AudioManager audio = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
        if (audio == null) return;
        int low = audio.getStreamMinVolume(AudioManager.STREAM_MUSIC);
        Native.volume(audio.getStreamVolume(AudioManager.STREAM_MUSIC) - low,
                audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC) - low,
                audio.isStreamMute(AudioManager.STREAM_MUSIC));
    }
}
