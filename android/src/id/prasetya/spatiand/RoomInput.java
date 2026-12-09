package id.prasetya.spatiand;

import android.inputmethodservice.InputMethodService;
import android.os.SystemClock;
import android.util.Log;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;

import java.util.ArrayDeque;

/**
 * Spatiand's own input method: how text that no key makes -- an emoji, CJK, anything Android's
 * virtual keyboard has no key for -- reaches the phone's own apps shown in the room.
 *
 * <p>The room types into an Android app by injecting keys (ShellHelper), which is all Android
 * gives the shell; a character no key makes can only be committed into the app's text field by
 * the input method Android has bound to it. So this one exists, with no keyboard of its own (the
 * room has the on-screen keyboard): it only commits what the room typed, plainly, never
 * composing, and never shows anything.
 *
 * <p>It never takes the phone over. The helper selects it (as the shell, in the secure settings
 * the Settings app writes) only when such text is typed into an app that has the room's keyboard,
 * keeping the wearer's own input method to give back -- which it does as soon as the room's
 * keyboard leaves that app, its window closes, the app's process or the helper ends (a new helper
 * gives back what a dead one left), or a text field of another app is given to this method (the
 * wearer typing on the phone's own screen). Without a helper it switches back itself.
 *
 * <p>Text reaches it in this process: the room (JNI, Shell.appText) hands it over here, and it is
 * committed only through the connection to a field that the helper confirms is on the display it
 * was meant for (ShellHelper.imeTarget). Until then it waits, with the keys typed after it, and is
 * typed by keys -- what no key makes counted and left out, as before -- when the method could not
 * be selected, or when it has waited too long (looked at as the next thing is typed, the room's
 * keyboard moves or the window closes: nothing here runs on a clock).
 *
 * <p>Nothing typed is ever logged, only how much: it may be a password.
 */
public final class RoomInput extends InputMethodService {
    static final String TAG = "spatiand-input";

    /**
     * How long typed text may wait for this method to reach the app's field. Selecting it and
     * moving the focus takes a fraction of a second; text still waiting after this found no
     * field (none focused in the app), and is typed by keys instead, so that keys typed after it
     * are not held for ever.
     */
    static final long WAIT_MS = 2000;

    static final KeyCharacterMap KEYS = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD);

    private static final Object LOCK = new Object();
    /** The room's display this method was selected for; -1 while it is not wanted. */
    private static int claimed = -1;
    /** Text (a String) and keys (an int[] and their down time) waiting, in the order typed. */
    private static final ArrayDeque<Object[]> waiting = new ArrayDeque<>();
    private static long waitingSince;
    /** The connection to the claimed display's focused field, once confirmed; null otherwise. */
    private static InputConnection field;
    private static EditorInfo fieldInfo;
    /** The running service, while Android has it bound. */
    private static volatile RoomInput running;

    // --- what the room asks, from the phone's apps' thread (Shell) ---

    /**
     * Text the room typed into the app on a display. Handed to this method when no key makes it,
     * or while this method is in use for that display (so that the order typed is kept); false
     * when it is for the keys.
     */
    static boolean type(int display, String text) {
        synchronized (LOCK) {
            if (claimed != display) {
                if (ShellHelper.keysFor(KEYS, text) != null) return false;
                // The room's keyboard moved here without saying so first: what waited is not
                // for this display.
                giveUpLocked("typed for another display");
                claimed = display;
            }
            if (!waiting.isEmpty() && SystemClock.uptimeMillis() - waitingSince > WAIT_MS) {
                giveUpLocked("no text field took it");
            }
            if (waiting.isEmpty()) waitingSince = SystemClock.uptimeMillis();
            waiting.add(new Object[] {text});
        }
        int said = Shell.imeOn(display);
        if (said < 0) {
            synchronized (LOCK) {
                giveUpLocked("this input method could not be selected");
                claimed = -1;
            }
            return true;
        }
        // Nothing changed: the field this method was given is still the one; otherwise Android
        // gives it the field anew (onStartInput), and what waits is committed then.
        if (said == 3) commitWaiting();
        return true;
    }

    /** A key for a display, held while text typed before it waits; false to inject it now. */
    static boolean holdKey(int display, int action, int keyCode, int meta, long downTime) {
        synchronized (LOCK) {
            if (claimed != display || waiting.isEmpty()) return false;
            if (SystemClock.uptimeMillis() - waitingSince > WAIT_MS) {
                giveUpLocked("no text field took it");
                return false;
            }
            waiting.add(new Object[] {new int[] {action, keyCode, meta}, downTime});
            return true;
        }
    }

    /** The room's keyboard is on the app of this display now, or (-1) on none of the phone's. */
    static void focus(int display) {
        synchronized (LOCK) {
            if (claimed < 0 || claimed == display) return;
            giveUpLocked("the room's keyboard has left the app");
            claimed = -1;
        }
        handBack("the room's keyboard has left the app");
    }

    /** The window of a display is closing; the helper gives the wearer's method back itself. */
    static void closed(int display) {
        synchronized (LOCK) {
            if (claimed != display) return;
            giveUpLocked("its window is closing");
            claimed = -1;
        }
    }

    /**
     * What waits typed as keys instead, in order, by the helper (which counts and leaves out what
     * no key makes), and forgotten here. Under LOCK.
     */
    private static void giveUpLocked(String why) {
        field = null;
        fieldInfo = null;
        if (waiting.isEmpty() || claimed < 0) {
            waiting.clear();
            return;
        }
        int texts = 0;
        for (Object[] item : waiting) if (item[0] instanceof String) texts++;
        Log.i(TAG, texts + " piece(s) of text typed by keys instead (" + why + ")");
        for (Object[] item : waiting) send(claimed, item);
        waiting.clear();
    }

    private static void send(int display, Object[] item) {
        if (item[0] instanceof String) {
            Shell.typeByKeys(display, (String) item[0]);
        } else {
            int[] key = (int[]) item[0];
            Shell.injectKey(display, key[0], key[1], key[2], (Long) item[1]);
        }
    }

    /** Commit what waits into the confirmed field, keys in their places; if there is one. */
    private static void commitWaiting() {
        synchronized (LOCK) {
            InputConnection to = field;
            if (to == null || claimed < 0) return;
            int chars = 0;
            to.beginBatchEdit();
            try {
                for (Object[] item : waiting) {
                    if (item[0] instanceof String) {
                        String text = (String) item[0];
                        chars += text.length();
                        commit(to, fieldInfo, text);
                    } else {
                        // A key typed after the text: after it, through the same connection.
                        int[] key = (int[]) item[0];
                        long now = SystemClock.uptimeMillis();
                        to.sendKeyEvent(new KeyEvent((Long) item[1], now, key[0], key[1], 0, key[2],
                                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, KeyEvent.FLAG_SOFT_KEYBOARD, android.view.InputDevice.SOURCE_KEYBOARD));
                    }
                }
            } finally {
                to.endBatchEdit();
            }
            waiting.clear();
            Log.i(TAG, chars + " character(s) committed on display " + claimed);
        }
    }

    /**
     * Text as it is, with a line's end as the field takes one: the field's own action (Search,
     * Send, Done...) where it has one, else Enter, which a field of many lines takes as a new line.
     */
    private static void commit(InputConnection to, EditorInfo info, String text) {
        int start = 0;
        for (int end; (end = text.indexOf('\n', start)) >= 0; start = end + 1) {
            if (end > start) to.commitText(text.substring(start, end), 1);
            int action = info == null ? EditorInfo.IME_ACTION_NONE : info.imeOptions & EditorInfo.IME_MASK_ACTION;
            boolean enterAction = info != null && (info.imeOptions & EditorInfo.IME_FLAG_NO_ENTER_ACTION) == 0;
            if (enterAction && action != EditorInfo.IME_ACTION_NONE) {
                to.performEditorAction(action);
            } else {
                long now = SystemClock.uptimeMillis();
                to.sendKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER, 0, 0,
                        KeyCharacterMap.VIRTUAL_KEYBOARD, 0, KeyEvent.FLAG_SOFT_KEYBOARD | KeyEvent.FLAG_EDITOR_ACTION));
                to.sendKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_ENTER, 0, 0,
                        KeyCharacterMap.VIRTUAL_KEYBOARD, 0, KeyEvent.FLAG_SOFT_KEYBOARD | KeyEvent.FLAG_EDITOR_ACTION));
            }
        }
        if (start < text.length()) to.commitText(text.substring(start), 1);
    }

    /**
     * The wearer's own input method given back: by the helper, which also takes this one off the
     * enabled ones; without one, by this method itself while it is the current one.
     */
    private static void handBack(String why) {
        new Thread(() -> {
            if (Shell.imeOff()) return;
            RoomInput self = running;
            if (self != null) self.switchBack(why);
        }, "input method").start();
    }

    /** Switch to the method used before this one, as an input method may itself. */
    private void switchBack(String why) {
        Log.i(TAG, "giving the keyboard back with no helper (" + why + ")");
        try {
            switchToPreviousInputMethod();
        } catch (Exception e) {
            Log.w(TAG, "could not give the keyboard back: " + e);
        }
    }

    // --- what Android tells it, on the main thread ---

    @Override
    public void onCreate() {
        super.onCreate();
        running = this;
    }

    @Override
    public void onDestroy() {
        if (running == this) running = null;
        synchronized (LOCK) {
            field = null;
            fieldInfo = null;
        }
        super.onDestroy();
    }

    /** No keyboard of its own, on any screen: the room has one. */
    @Override
    public boolean onEvaluateInputViewShown() {
        return false;
    }

    @Override
    public boolean onEvaluateFullscreenMode() {
        return false;
    }

    @Override
    public boolean onShowInputRequested(int flags, boolean configChange) {
        return false;
    }

    /**
     * A text field is given to this method. The one the room types into once the helper confirms
     * it is on the claimed display, and what waits is committed into it; one elsewhere -- the
     * phone's own screen -- means the wearer's own input method is wanted there, unless text
     * is waiting for the switch to the room's display, which tells this method of that field
     * next.
     */
    @Override
    public void onStartInput(EditorInfo info, boolean restarting) {
        super.onStartInput(info, restarting);
        int display;
        synchronized (LOCK) {
            display = claimed;
            field = null;
            fieldInfo = null;
        }
        if (display < 0) {
            handBack("no app in the room wants it");
            return;
        }
        boolean ours = info != null && Shell.imeTarget(display, info.packageName);
        boolean waits;
        synchronized (LOCK) {
            if (claimed != display) return;
            waits = !waiting.isEmpty();
            if (ours) {
                field = getCurrentInputConnection();
                fieldInfo = info;
            }
        }
        if (ours) {
            commitWaiting();
        } else if (!waits) {
            synchronized (LOCK) {
                claimed = -1;
            }
            handBack("a text field elsewhere wants a keyboard");
        }
    }

    @Override
    public void onFinishInput() {
        synchronized (LOCK) {
            field = null;
            fieldInfo = null;
        }
        super.onFinishInput();
    }
}
