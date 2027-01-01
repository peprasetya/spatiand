package id.prasetya.spatiand;

import android.content.AttributionSource;
import android.content.ComponentName;
import android.content.Context;
import android.content.ContextWrapper;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioRecord;
import android.os.ParcelFileDescriptor;
import android.content.Intent;
import android.hardware.display.VirtualDisplayConfig;
import android.net.LocalServerSocket;
import android.os.Binder;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.RemoteException;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;

import java.io.File;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.HashMap;
import java.util.Map;

/**
 * Spatiand's hands on the phone as the shell user: what lets the room show Android's own apps.
 *
 * <p>Android gives an ordinary app no way to put another app on a display it made, to touch it
 * there, or to take its sound. The shell user (adb's) may do all three, so this program runs as
 * that user and does them for the app, which reaches it through the Binder this class is. It is
 * started by Spatiand itself through the phone's own Wireless debugging ({@code AdbStarter}), or
 * by hand over adb ({@code tools/beam-shell/run.sh}):
 *
 * <pre>
 *   CLASSPATH=$(pm path id.prasetya.spatiand | cut -d: -f2) setsid app_process /system/bin \
 *       --nice-name=spatiand-shell id.prasetya.spatiand.ShellHelper
 * </pre>
 *
 * <p>It hands itself to the app through the app's {@link ShellProvider}, and again whenever the
 * app's process is new; it answers no one but that app. One runs at a time: a newer one tells
 * the one before it to go. Nothing of it outlives a reboot, which is Android's rule for anything
 * started this way.
 */
public final class ShellHelper extends Binder {
    /**
     * Told to the app on attaching; the app starts a new helper when its own is newer. 5: it
     * hands itself only to the APK it was started from, and types text (2026-12-09). 6: it
     * selects Spatiand's own input method for text no key types, and gives the buddy's own back
     * (2026-12-09). 7: told by Android when the app's process starts and when the tasks change,
     * instead of looking every second or two (2026-12-11). 9: it says that a clip is sensitive, and
     * reads it when it is pasted (2026-12-28).
     */
    static final int VERSION = 9;
    static final String TAG = "spatiand-shell";
    static final String PACKAGE = "id.prasetya.spatiand";
    static final String AUTHORITY = PACKAGE + ".shell";
    static final String LOCK = "spatiand-shell";
    /** The APK this was started from, as the command that started it named it. */
    static final String APK = System.getenv("CLASSPATH");

    // What the app asks; the numbers are the wire, shared with Shell.java.
    static final int CREATE_DISPLAY = 1;
    static final int RESIZE_DISPLAY = 2;
    static final int RELEASE_DISPLAY = 3;
    static final int LAUNCH = 4;
    static final int MOTION = 5;
    static final int KEY = 6;
    static final int TEXT = 7;
    static final int QUIT = 9;
    static final int PING = 10;
    static final int TASKS = 11;
    static final int GRANT_SECURE_SETTINGS = 12;
    static final int SOUND = 14;
    static final int MOVE_TASK = 16;
    static final int TOUCH = 17;
    // Since version 3.
    static final int CLIP_STAMP = 18;
    static final int CLIP_TEXT = 19;
    static final int BLUETOOTH = 20;
    static final int SEND_INTENT = 21;
    // Since version 6.
    static final int IME_ON = 22;
    static final int IME_OFF = 23;
    static final int IME_TARGET = 24;
    // Since version 9: a clip marked sensitive, said to be one, and read when something pastes it.
    static final int CLIP_SECRET = 25;
    static final int CLIP_SECRET_TEXT = 26;

    // What this tells the app, on the Binder the app gave when it attached.
    static final int TOLD_EMPTY = 1;
    static final int TOLD_SECURE = 2;
    /** The clipboard has changed (since version 5): the app looks, if it may not itself. */
    static final int TOLD_CLIP = 3;

    /** Spatiand's own input method ({@code RoomInput}), as Android names an input method. */
    static final String IME = PACKAGE + "/.RoomInput";
    /**
     * The input method the buddy had before Spatiand's was selected, kept until it is given back:
     * a file of the shell's own, so that a helper started after one that died -- killed, or gone
     * with adbd -- finds it and gives it back at its start.
     */
    static final File IME_BEFORE = new File("/data/local/tmp/spatiand-ime-before");

    /**
     * Every app's display: its own picture, its own touch and focus, and its apps closed with it.
     *
     * <p>In the phone's own power group: awake while the phone's screen is, which Spatiand keeps
     * on while it is in use, and woken with it. A group of its own (OWN_DISPLAY_GROUP, which
     * ALWAYS_UNLOCKED needs) went to sleep with the phone and never woke again: nothing the
     * shell may call -- user activity, a wake key, a screen wake lock on that display -- woke or
     * held it, so an app went dark for good. So a locked phone shows "Unlock your device to
     * continue" in an app's window, as it puts its lock over the room itself.
     *
     * <p>Not SECURE (4): that needs CAPTURE_SECURE_VIDEO_OUTPUT, which only system apps have, so
     * an app that protects its picture shows black here (see docs/beam-pro.md).
     */
    static final int FLAGS = 1 /* PUBLIC */ | 8 /* OWN_CONTENT_ONLY */ | 64 /* SUPPORTS_TOUCH */
            | 256 /* DESTROY_CONTENT_ON_REMOVAL */ | 1024 /* TRUSTED */ | 8192 /* TOUCH_FEEDBACK_DISABLED */
            | 16384 /* OWN_FOCUS */;

    static final class Display {
        int id;
        Object callback;
        int width, height, dpi;
        boolean hadTask;
        /** Whether a window on it is FLAG_SECURE, as last told to the app. */
        boolean secure;
        /** Its app's sound, taken off the speakers for the room (see {@link #sound}). */
        Object policy;
        AudioRecord record;
        /**
         * Its tasks while they are lent to another display (the glasses', for an app shown flat:
         * {@link #moveTask}); empty otherwise. A display whose app is away is not an empty one.
         */
        volatile int[] lent = {};
    }

    final Map<Integer, Display> displays = new HashMap<>();
    final Object displayManager;
    final Method createVirtualDisplay, resizeVirtualDisplay, setVirtualDisplaySurface, releaseVirtualDisplay;
    final Class<?> callbackClass;
    final Object activityManager;
    final Object activityTaskManager;
    final Object inputManager;
    final Method injectInputEvent;
    final Method setDisplayId;

    final KeyCharacterMap characters = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD);

    /** The app's uid, the only caller answered; and its Binder, to tell it things. */
    volatile int appUid = -1;
    volatile IBinder app;

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        LocalServerSocket lock = takeLock();
        if (lock == null) {
            log("could not take over from the helper before");
            System.exit(1);
        }
        ShellHelper helper = new ShellHelper();
        log("running as uid " + android.os.Process.myUid() + ", version " + VERSION);
        // The system's context made here, on the main thread, before any Binder call can want it.
        try {
            helper.context();
        } catch (Exception e) {
            log("no system context yet: " + e);
        }
        // A helper before this one died with Spatiand's input method selected: the buddy's own
        // back, before anything else.
        helper.imeOff("left selected by a helper before this one");
        helper.watchApp();
        // Binder calls arrive on the threads app_process starts for them; this one only waits.
        Looper.loop();
    }

    /**
     * The lock is an abstract socket only one process can hold. A helper already holding it is
     * asked to go through the socket itself, so a newer program replaces an older one.
     */
    static LocalServerSocket takeLock() throws Exception {
        for (int attempt = 0; attempt < 20; attempt++) {
            try {
                LocalServerSocket server = new LocalServerSocket(LOCK);
                Thread t = new Thread(() -> {
                    while (true) {
                        try (android.net.LocalSocket peer = server.accept()) {
                            // Only another shell process may say so: the app has its Binder.
                            if (peer.getPeerCredentials().getUid() == android.os.Process.myUid()) {
                                log("a newer helper is starting; going");
                                System.exit(0);
                            }
                        } catch (Exception e) {
                            log("lock: " + e);
                        }
                    }
                }, "lock");
                t.setDaemon(true);
                t.start();
                return server;
            } catch (java.io.IOException taken) {
                try (android.net.LocalSocket s = new android.net.LocalSocket()) {
                    s.connect(new android.net.LocalSocketAddress(LOCK));
                } catch (java.io.IOException gone) {
                    // Gone between the two: try again.
                }
                Thread.sleep(150);
            }
        }
        return null;
    }

    static void log(String line) {
        System.out.println(line);
        android.util.Log.i(TAG, line);
    }

    static Object service(String name, String stub) throws Exception {
        IBinder binder = (IBinder) Class.forName("android.os.ServiceManager")
                .getMethod("getService", String.class).invoke(null, name);
        return Class.forName(stub + "$Stub").getMethod("asInterface", IBinder.class).invoke(null, binder);
    }

    static Method method(Object target, String name) {
        Method found = null;
        for (Method m : target.getClass().getMethods()) {
            if (m.getName().equals(name)) found = m;
        }
        return found;
    }

    ShellHelper() throws Exception {
        displayManager = service("display", "android.hardware.display.IDisplayManager");
        createVirtualDisplay = method(displayManager, "createVirtualDisplay");
        resizeVirtualDisplay = method(displayManager, "resizeVirtualDisplay");
        setVirtualDisplaySurface = method(displayManager, "setVirtualDisplaySurface");
        releaseVirtualDisplay = method(displayManager, "releaseVirtualDisplay");
        callbackClass = Class.forName("android.hardware.display.IVirtualDisplayCallback");
        activityManager = service("activity", "android.app.IActivityManager");
        activityTaskManager = service("activity_task", "android.app.IActivityTaskManager");
        inputManager = service("input", "android.hardware.input.IInputManager");
        injectInputEvent = inputManager.getClass().getMethod("injectInputEvent", InputEvent.class, int.class);
        setDisplayId = InputEvent.class.getMethod("setDisplayId", int.class);
    }

    // --- being found by the app ---

    /**
     * What Android tells this, and what it does then, one at a time: attaching to the app, looking
     * at the apps' displays. A thread that sleeps until it is told something.
     */
    final android.os.Handler events;

    {
        android.os.HandlerThread thread = new android.os.HandlerThread("events");
        thread.setDaemon(true);
        thread.start();
        events = new android.os.Handler(thread.getLooper());
    }

    /**
     * One of Android's callback interfaces (an AIDL {@code oneway} one: IUidObserver,
     * ITaskStackListener) answered by name. Their classes are hidden, so this is a plain Binder
     * that says it is one; which call is which is read from the interface's own Stub, so a newer
     * Android that numbers them otherwise is still understood. Calls arrive on Binder threads.
     */
    static final class Listener extends Binder {
        interface Told {
            void told(String name, Parcel data);
        }

        final String iface;
        final Map<Integer, String> names = new HashMap<>();
        final Told told;

        Listener(String iface, Told told) throws Exception {
            this.iface = iface;
            this.told = told;
            attachInterface(null, iface);
            for (java.lang.reflect.Field f : Class.forName(iface + "$Stub").getDeclaredFields()) {
                if (!f.getName().startsWith("TRANSACTION_")) continue;
                f.setAccessible(true);
                names.put(f.getInt(null), f.getName().substring("TRANSACTION_".length()));
            }
        }

        /** As the interface's type, for the call that registers it. */
        Object asInterface() throws Exception {
            return Class.forName(iface + "$Stub").getMethod("asInterface", IBinder.class).invoke(null, this);
        }

        @Override
        protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws RemoteException {
            if (code == INTERFACE_TRANSACTION) return super.onTransact(code, data, reply, flags);
            // Only the system calls these.
            int caller = Binder.getCallingUid();
            if (caller != 1000 /* system */ && caller != 0) return false;
            String name = names.get(code);
            if (name == null) return false;
            data.enforceInterface(iface);
            told.told(name, data);
            return true;
        }
    }

    /**
     * Hand this Binder to the app whenever its process is new, for as long as this runs: Android
     * says when the app's uid has a process again (a uid observer for that uid alone; the shell may
     * register one), and this attaches if the app it has is gone. And go when the APK this runs
     * from is gone (Spatiand updated or removed): checked when the app's processes end, as an
     * update and a removal end them, and when the APK's file is unlinked (a watch on it).
     *
     * <p>Until 2026-12-11 a thread read every process's command line in /proc every 1.5 s for as
     * long as this lived, about 2.9 s of CPU a minute on the Beam Pro with nothing shown.
     */
    void watchApp() {
        // The app that started this is running: attached at once.
        events.post(this::attachIfNew);
        int uid = packageUid();
        try {
            Listener observer = new Listener("android.app.IUidObserver", (name, data) -> {
                if (name.equals("onUidStateChanged")) {
                    int whose = data.readInt();
                    int state = data.readInt();
                    // NONEXISTENT (20): no process. Any other state: it has one.
                    if ((uid < 0 || whose == uid) && state < 20) events.post(this::attachIfNew);
                } else if (name.equals("onUidGone")) {
                    int whose = data.readInt();
                    if (uid < 0 || whose == uid) events.post(this::goIfRemoved);
                }
            });
            int which = 1 /* UID_OBSERVER_PROCSTATE */ | 2 /* UID_OBSERVER_GONE */;
            if (uid >= 0) {
                // Told of that uid alone, each change of its process state: one that thaws or
                // comes forward is attached to if an attach failed while it was frozen.
                Method register = activityManager.getClass().getMethod("registerUidObserverForUids",
                        Class.forName("android.app.IUidObserver"), int.class, int.class, String.class, int[].class);
                register.invoke(activityManager, observer.asInterface(), which, -1, "com.android.shell", new int[] {uid});
            } else {
                // Every uid, only when it gains its first process or loses its last
                // (the cut at CACHED_EMPTY, 19).
                Method register = activityManager.getClass().getMethod("registerUidObserver",
                        Class.forName("android.app.IUidObserver"), int.class, int.class, String.class);
                register.invoke(activityManager, observer.asInterface(), which, 19, "com.android.shell");
            }
            log("told when uid " + (uid >= 0 ? uid : "(any)") + " starts a process");
        } catch (Exception e) {
            Throwable cause = e instanceof java.lang.reflect.InvocationTargetException ? e.getCause() : e;
            log("cannot be told when the app starts: " + cause);
        }
        if (APK != null) {
            apkWatch = new android.os.FileObserver(new File(APK),
                    android.os.FileObserver.ATTRIB | android.os.FileObserver.DELETE_SELF
                            | android.os.FileObserver.MOVE_SELF) {
                @Override
                public void onEvent(int event, String path) {
                    // Unlinked shows as ATTRIB (its link count): this process keeps it open.
                    events.post(ShellHelper.this::goIfRemoved);
                }
            };
            apkWatch.startWatching();
        }
    }

    /** Kept, or the watch on the APK would stop when it is collected. */
    android.os.FileObserver apkWatch;

    /** The uid Android gives Spatiand's package; -1 if it could not be asked. */
    int packageUid() {
        try {
            Object pm = service("package", "android.content.pm.IPackageManager");
            Method get = pm.getClass().getMethod("getPackageUid", String.class, long.class, int.class);
            return (Integer) get.invoke(pm, PACKAGE, 0L, 0);
        } catch (Exception e) {
            log("no uid for " + PACKAGE + ": " + e);
            return -1;
        }
    }

    /** On the events thread: attach unless the app's process this has is still alive. */
    void attachIfNew() {
        IBinder current = app;
        if (!apkThere() || current == null || !current.isBinderAlive()) attach();
    }

    /** On the events thread: Spatiand updated or removed: attach says so to its provider, and goes. */
    void goIfRemoved() {
        if (!apkThere()) attach();
    }

    static boolean apkThere() {
        return APK != null && new File(APK).exists();
    }

    /** Log why, and end: nothing this holds is handed to anyone. */
    static void going(String why) {
        log(why + ": going");
        System.exit(0);
    }

    /**
     * Call the app's ShellProvider with this Binder; it answers with its own.
     *
     * <p>Only to the APK this was started from. The helper outlives the app's removal (it lives
     * as long as adbd does), and any app installed after could claim the authority, or take the
     * package's name, and so be handed the shell's hands: so the provider must be the package's,
     * from this very APK, and the uid answered is the one Android gives that APK, not the one the
     * reply names. When Spatiand has been updated it runs from another APK: its provider is told
     * so ("replace", with nothing of this in it) and starts a helper from its own APK, as it did
     * when this handed itself over and was told to go.
     */
    boolean attach() {
        boolean apkThere = apkThere();
        Binder token = new Binder();
        boolean held = false;
        try {
            Method get = activityManager.getClass().getMethod("getContentProviderExternal",
                    String.class, int.class, IBinder.class, String.class);
            Object holder = get.invoke(activityManager, AUTHORITY, 0, token, TAG);
            if (holder == null) {
                // Gone with its package: removed. Gone with the package still there: being
                // updated (its provider, asked during the install, does not answer); the updated
                // app starts a helper of its own (AdbStarter.Updated), which takes over.
                if (!apkThere && packageUid() < 0) going("Spatiand has been removed (" + APK + " is gone)");
                if (!apkThere) {
                    log("Spatiand is being updated (" + APK + " is gone); the updated one replaces this");
                    return false;
                }
                log("no " + AUTHORITY + ": is Spatiand installed?");
                return false;
            }
            held = true;
            android.content.pm.ProviderInfo info =
                    (android.content.pm.ProviderInfo) holder.getClass().getField("info").get(holder);
            Object provider = holder.getClass().getField("provider").get(holder);
            if (info == null || info.applicationInfo == null || !PACKAGE.equals(info.packageName)) {
                going(AUTHORITY + " is not Spatiand's but " + (info == null ? "unknown" : info.packageName) + "'s");
            }
            AttributionSource source = new AttributionSource.Builder(android.os.Process.myUid())
                    .setPackageName("com.android.shell").build();
            Method call = provider.getClass().getMethod("call", AttributionSource.class, String.class,
                    String.class, String.class, Bundle.class);
            if (!apkThere || !APK.equals(info.applicationInfo.sourceDir)) {
                try {
                    call.invoke(provider, source, AUTHORITY, "replace", null, null);
                } catch (Exception e) {
                    log("could not tell Spatiand to start a helper of its own: " + e);
                }
                going("Spatiand runs from " + info.applicationInfo.sourceDir + " now, not from " + APK);
            }
            Bundle extras = new Bundle();
            extras.putBinder("helper", this);
            extras.putInt("version", VERSION);
            // Which APK this runs from: the app replaces a helper left from before an update.
            extras.putString("apk", APK);
            // Answered from now: the app calls as soon as it has this (its clipboard's stamp), and
            // was refused until 2026-12-11, its uid set only after the reply.
            appUid = info.applicationInfo.uid;
            Bundle reply = (Bundle) call.invoke(provider, source, AUTHORITY, "attach", null, extras);
            letGo(token);
            held = false;
            if (reply == null) return false;
            if (reply.getBoolean("go", false)) {
                log("Spatiand has been updated since this started: going");
                System.exit(0);
            }
            IBinder before = app, now = reply.getBinder("app");
            // A new process of the app knows nothing of what the one before it asked for.
            if (before != null && !before.equals(now)) {
                releaseAll("the app's process is new");
                imeOff("the app's process is new");
            }
            app = now;
            if (now != null) {
                try {
                    now.linkToDeath(() -> {
                        if (app == now) {
                            releaseAll("the app's process has ended");
                            imeOff("the app's process has ended");
                        }
                    }, 0);
                } catch (RemoteException gone) {
                    releaseAll("the app's process has ended");
                    imeOff("the app's process has ended");
                }
            }
            log("attached to the app, uid " + appUid);
            watchClipboard();
            return true;
        } catch (Exception e) {
            Throwable cause = e instanceof java.lang.reflect.InvocationTargetException ? e.getCause() : e;
            log("could not reach the app: " + cause);
            return false;
        } finally {
            // A call that threw left Android holding the app's provider for this, each time one
            // more, and with it the app's process, until the helper itself ended.
            if (held) letGo(token);
        }
    }

    /** Android's hold on the app's provider, asked for in {@link #attach} under this token, given back. */
    void letGo(Binder token) {
        try {
            activityManager.getClass().getMethod("removeContentProviderExternalAsUser",
                    String.class, IBinder.class, int.class).invoke(activityManager, AUTHORITY, token, 0);
        } catch (Exception e) {
            log("could not let go of " + AUTHORITY + ": " + e);
        }
    }

    /** Tell the app something, on its Binder: one-way, so a busy app never holds this up. */
    void tell(int what, int display, int... more) {
        IBinder to = app;
        if (to == null) return;
        Parcel data = Parcel.obtain();
        try {
            data.writeInt(display);
            for (int m : more) data.writeInt(m);
            to.transact(what, data, null, IBinder.FLAG_ONEWAY);
        } catch (RemoteException e) {
            log("could not tell the app: " + e);
        } finally {
            data.recycle();
        }
    }

    // --- what the app asks ---

    @Override
    protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws RemoteException {
        if (code == INTERFACE_TRANSACTION || code == DUMP_TRANSACTION) return super.onTransact(code, data, reply, flags);
        if (Binder.getCallingUid() != appUid) {
            log("refused a call from uid " + Binder.getCallingUid());
            return false;
        }
        try {
            switch (code) {
                case PING:
                    answer(reply, VERSION);
                    return true;
                case CREATE_DISPLAY: {
                    String name = data.readString();
                    int width = data.readInt(), height = data.readInt(), dpi = data.readInt();
                    Surface surface = data.readInt() != 0 ? Surface.CREATOR.createFromParcel(data) : null;
                    int id = createDisplay(name, width, height, dpi, surface);
                    answer(reply, id);
                    return true;
                }
                case RESIZE_DISPLAY: {
                    int id = data.readInt();
                    int width = data.readInt(), height = data.readInt(), dpi = data.readInt();
                    Surface surface = data.readInt() != 0 ? Surface.CREATOR.createFromParcel(data) : null;
                    resizeDisplay(id, width, height, dpi, surface);
                    answer(reply);
                    return true;
                }
                case RELEASE_DISPLAY:
                    releaseDisplay(data.readInt());
                    answer(reply);
                    return true;
                case LAUNCH: {
                    int id = data.readInt();
                    String component = data.readString();
                    // Since version 2: a file for the app to open, which the app has granted it.
                    String uri = data.dataAvail() > 0 ? data.readString() : null;
                    String type = data.dataAvail() > 0 ? data.readString() : null;
                    int result = launch(id, component, uri, type);
                    answer(reply, result);
                    return true;
                }
                case MOTION: {
                    int id = data.readInt();
                    int action = data.readInt(), buttons = data.readInt(), actionButton = data.readInt();
                    float x = data.readFloat(), y = data.readFloat();
                    float vscroll = data.readFloat(), hscroll = data.readFloat();
                    long downTime = data.readLong();
                    motion(id, action, buttons, actionButton, x, y, vscroll, hscroll, downTime);
                    return true;
                }
                case KEY: {
                    int id = data.readInt();
                    int action = data.readInt(), keyCode = data.readInt(), meta = data.readInt();
                    long downTime = data.readLong();
                    key(id, action, keyCode, meta, downTime);
                    return true;
                }
                case TEXT: {
                    int id = data.readInt();
                    text(id, data.readString());
                    return true;
                }
                case TASKS: {
                    int id = data.readInt();
                    answer(reply, tasksOn(id));
                    return true;
                }
                case GRANT_SECURE_SETTINGS: {
                    // What lets the app turn Wireless debugging on after a restart; asked only
                    // when the buddy said so (AdbStarter).
                    Process grant = new ProcessBuilder("pm", "grant", PACKAGE,
                            "android.permission.WRITE_SECURE_SETTINGS").redirectErrorStream(true).start();
                    String said = new String(grant.getInputStream().readAllBytes()).trim();
                    int exit = grant.waitFor();
                    log("granted the app WRITE_SECURE_SETTINGS: " + exit + (said.isEmpty() ? "" : " " + said));
                    answer(reply, exit);
                    return true;
                }
                case MOVE_TASK: {
                    int from = data.readInt(), to = data.readInt();
                    moveTask(from, to);
                    answer(reply);
                    return true;
                }
                case TOUCH: {
                    int id = data.readInt(), action = data.readInt();
                    float x = data.readFloat(), y = data.readFloat();
                    long downTime = data.readLong();
                    touch(id, action, x, y, downTime);
                    return true;
                }
                case SOUND: {
                    int id = data.readInt();
                    int uid = data.readInt();
                    // On the main thread: an AudioPolicy wants a Looper, which Binder's have not.
                    java.util.concurrent.FutureTask<ParcelFileDescriptor> made =
                            new java.util.concurrent.FutureTask<>(() -> sound(id, uid));
                    android.os.Handler main = new android.os.Handler(Looper.getMainLooper());
                    main.post(made);
                    ParcelFileDescriptor pipe;
                    try {
                        pipe = made.get(5, java.util.concurrent.TimeUnit.SECONDS);
                    } catch (java.util.concurrent.TimeoutException late) {
                        // It still finishes, later, with the sound taken and nobody to read it:
                        // let go of then, on the main thread, after it.
                        log("display " + id + ": taking its sound took too long; let go of when done");
                        main.post(() -> {
                            try {
                                ParcelFileDescriptor unread = made.get();
                                if (unread != null) unread.close();
                            } catch (Exception ignored) {
                                // It failed, and let go of what it had itself.
                            }
                            synchronized (ShellHelper.this) {
                                Display d = displays.get(id);
                                if (d != null) stopSound(d);
                            }
                        });
                        throw late;
                    }
                    if (reply != null) {
                        reply.writeNoException();
                        reply.writeInt(pipe != null ? 1 : 0);
                        if (pipe != null) {
                            reply.writeFileDescriptor(pipe.getFileDescriptor());
                            pipe.close();
                        }
                    }
                    return true;
                }
                case CLIP_STAMP: {
                    long stamp = clipStamp();
                    if (reply != null) {
                        reply.writeNoException();
                        reply.writeLong(stamp);
                    }
                    return true;
                }
                case CLIP_TEXT: {
                    String text = clipText(false);
                    if (reply != null) {
                        reply.writeNoException();
                        reply.writeString(text);
                    }
                    return true;
                }
                case CLIP_SECRET: {
                    boolean secret = PhoneClipboard.othersSecret(clipboard().getPrimaryClipDescription());
                    answer(reply, secret ? 1 : 0);
                    return true;
                }
                case CLIP_SECRET_TEXT: {
                    String text = clipText(true);
                    if (reply != null) {
                        reply.writeNoException();
                        reply.writeString(text);
                    }
                    return true;
                }
                case BLUETOOTH: {
                    String op = data.readString(), address = data.readString();
                    answer(reply, bluetooth(op, address));
                    return true;
                }
                case SEND_INTENT: {
                    int id = data.readInt();
                    android.app.PendingIntent intent = android.app.PendingIntent.readPendingIntentOrNullFromParcel(data);
                    answer(reply, sendIntent(id, intent));
                    return true;
                }
                case IME_ON:
                    answer(reply, imeOn(data.readInt()));
                    return true;
                case IME_OFF:
                    imeOff("asked by the app");
                    answer(reply);
                    return true;
                case IME_TARGET: {
                    int id = data.readInt();
                    answer(reply, imeTarget(id, data.readString()) ? 1 : 0);
                    return true;
                }
                case QUIT:
                    answer(reply);
                    log("asked to go");
                    for (Display d : displays.values().toArray(new Display[0])) releaseDisplay(d.id);
                    imeOff("the helper was asked to go");
                    new Thread(() -> {
                        SystemClock.sleep(100);
                        System.exit(0);
                    }).start();
                    return true;
                default:
                    return false;
            }
        } catch (Exception e) {
            Throwable cause = e instanceof java.lang.reflect.InvocationTargetException ? e.getCause() : e;
            // What failed inside, not the wrappers it came through (the sound's, from the main thread).
            Throwable inner = cause;
            while ((inner instanceof java.util.concurrent.ExecutionException
                    || inner instanceof java.lang.reflect.InvocationTargetException) && inner.getCause() != null) {
                inner = inner.getCause();
            }
            log("call " + code + " failed: " + (inner == cause ? cause : cause + ", from " + inner));
            if (reply != null && (flags & FLAG_ONEWAY) == 0) {
                reply.writeException(cause instanceof RuntimeException ? (RuntimeException) cause
                        : new IllegalStateException(String.valueOf(cause)));
                return true;
            }
            return false;
        }
    }

    /** Reply that the call went well, with its result; nothing for a one-way call. */
    static void answer(Parcel reply, int result) {
        if (reply == null) return;
        reply.writeNoException();
        reply.writeInt(result);
    }

    static void answer(Parcel reply) {
        if (reply != null) reply.writeNoException();
    }

    // --- displays ---

    synchronized int createDisplay(String name, int width, int height, int dpi, Surface surface) throws Exception {
        Binder token = new Binder();
        Object callback = Proxy.newProxyInstance(callbackClass.getClassLoader(), new Class<?>[] {callbackClass},
                (proxy, m, a) -> {
                    switch (m.getName()) {
                        case "asBinder": return token;
                        case "hashCode": return System.identityHashCode(proxy);
                        case "equals": return proxy == a[0];
                        case "toString": return name;
                        default: return null;
                    }
                });
        int id = makeDisplay(name, width, height, dpi, surface, callback, FLAGS);
        if (id < 0) {
            // Kept, it stood in the list for good, and the tasks were watched for a display that is not there.
            log("Android made no display for " + name + " (" + id + ")");
            return -1;
        }
        Display d = new Display();
        d.id = id;
        d.callback = callback;
        d.width = width;
        d.height = height;
        d.dpi = dpi;
        displays.put(id, d);
        watchTasks(true);
        log("display " + id + ": " + name + ", " + width + "x" + height + " at " + dpi + " dpi");
        return id;
    }

    int makeDisplay(String name, int width, int height, int dpi, Surface surface, Object callback, int flags)
            throws Exception {
        VirtualDisplayConfig.Builder config = new VirtualDisplayConfig.Builder(name, width, height, dpi)
                .setFlags(flags)
                .setRequestedRefreshRate(60);
        if (surface != null) config.setSurface(surface);
        VirtualDisplayConfig built = config.build();
        Object[] call = new Object[createVirtualDisplay.getParameterCount()];
        Class<?>[] types = createVirtualDisplay.getParameterTypes();
        for (int i = 0; i < call.length; i++) {
            if (types[i] == VirtualDisplayConfig.class) call[i] = built;
            else if (types[i] == callbackClass) call[i] = callback;
            else if (types[i] == String.class) call[i] = "com.android.shell";
        }
        return (Integer) createVirtualDisplay.invoke(displayManager, call);
    }

    synchronized void resizeDisplay(int id, int width, int height, int dpi, Surface surface) throws Exception {
        Display d = displays.get(id);
        if (d == null) return;
        // The new surface first: resizing alone would draw the new size into the old buffers.
        if (surface != null) setVirtualDisplaySurface.invoke(displayManager, d.callback, surface);
        resizeVirtualDisplay.invoke(displayManager, d.callback, width, height, dpi);
        d.width = width;
        d.height = height;
        d.dpi = dpi;
    }

    synchronized void releaseDisplay(int id) throws Exception {
        Display d = displays.remove(id);
        if (d == null) return;
        stopSound(d);
        releaseVirtualDisplay.invoke(displayManager, d.callback);
        log("display " + id + " released");
        if (displays.isEmpty()) watchTasks(false);
        if (imeDisplay == id) imeOff("display " + id + " is closed");
    }

    /**
     * The app's process has gone -- swiped away, crashed, killed -- and with it the windows its
     * displays were shown in and the readers of their sound: every display is let go of, its
     * app closed with it and its sound back on the speakers. They stayed, the apps running on
     * displays nobody showed and mute, for as long as this helper lived. An app lent the
     * glasses is brought home first, to be closed with the rest.
     */
    void releaseAll(String why) {
        Display[] all;
        synchronized (this) {
            all = displays.values().toArray(new Display[0]);
        }
        if (all.length == 0) return;
        log(why + ": letting go of " + all.length + " display(s)");
        for (Display d : all) {
            try {
                if (d.lent.length > 0) moveTask(-1, d.id);
                releaseDisplay(d.id);
            } catch (Exception e) {
                Throwable cause = e instanceof java.lang.reflect.InvocationTargetException ? e.getCause() : e;
                log("display " + d.id + ": " + cause);
            }
        }
    }

    // --- sound ---

    volatile Context context;
    volatile AudioManager audio;
    /** The context's own lock, not the helper's: see {@link #context()}. */
    private final Object contextLock = new Object();

    /**
     * The system's context, as the shell's: what an AudioManager, an AudioPolicy and the clipboard
     * need. Made on the main thread, from any thread asking: the ActivityThread it comes from makes
     * a Handler as it is made, which wants a Looper, and a Binder thread has none -- the clipboard's
     * first call (CLIP_STAMP, on a Binder thread, before any sound had made the context on the main
     * thread) failed so, every second, from the install of 2026-11-19. Under a lock of its own, so
     * that a caller holding the helper waits on nothing the main thread needs. {@link #main} makes it
     * at the start; this is for a start that could not.
     */
    Context context() throws Exception {
        Context made = context;
        if (made != null) return made;
        if (Looper.myLooper() == Looper.getMainLooper()) return makeContext();
        java.util.concurrent.FutureTask<Context> task = new java.util.concurrent.FutureTask<>(this::makeContext);
        new android.os.Handler(Looper.getMainLooper()).post(task);
        return task.get(5, java.util.concurrent.TimeUnit.SECONDS);
    }

    private Context makeContext() throws Exception {
        synchronized (contextLock) {
            if (context != null) return context;
            Context made = systemContext();
            audio = made.getSystemService(AudioManager.class);
            context = made;
            return made;
        }
    }

    private Context systemContext() throws Exception {
        Class<?> threads = Class.forName("android.app.ActivityThread");
        java.lang.reflect.Constructor<?> make = threads.getDeclaredConstructor();
        make.setAccessible(true);
        Object thread = make.newInstance();
        java.lang.reflect.Field current = threads.getDeclaredField("sCurrentActivityThread");
        current.setAccessible(true);
        current.set(null, thread);
        Method system = threads.getDeclaredMethod("getSystemContext");
        system.setAccessible(true);
        Context base = (Context) system.invoke(thread);
        return new ContextWrapper(base) {
            @Override
            public String getPackageName() {
                return "com.android.shell";
            }

            @Override
            public String getOpPackageName() {
                return "com.android.shell";
            }

            @Override
            public AttributionSource getAttributionSource() {
                return new AttributionSource.Builder(android.os.Process.myUid()).setPackageName("com.android.shell").build();
            }

            @Override
            public Context getApplicationContext() {
                return this;
            }
        };
    }

    /**
     * Take the sound of the app with this uid off the speakers and hand it to the app, for the
     * room to place at its window: an AudioPolicy (the shell may route audio) whose one mix is
     * every player of that uid, looped back -- not also played -- into a recorder read here, and
     * written down a pipe as 16-bit stereo at 48 kHz. Returns the pipe's reading end, or null.
     *
     * <p>All of the app's sound is taken, whatever its usage or capture policy: a mix that only
     * loops back is routing, which Android's audio policy matches by uid alone (the usage and
     * ALLOW_CAPTURE_BY_* checks are for mixes that loop back and also render, the public
     * playback capture).
     */
    synchronized ParcelFileDescriptor sound(int id, int uid) throws Exception {
        Display d = displays.get(id);
        if (d == null) return null;
        stopSound(d);
        context();
        Class<?> rules = Class.forName("android.media.audiopolicy.AudioMixingRule$Builder");
        Object rule = rules.getConstructor().newInstance();
        rules.getMethod("addMixRule", int.class, Object.class).invoke(rule, 4 /* RULE_MATCH_UID */, uid);
        // Not allowPrivilegedPlaybackCapture: that is the assistants' capture of everything, and
        // Android holds it to 16 kHz mono ("Privileged audio capture sample rate 48000 can not
        // be over 16000"), so no sound was ever taken. A mix that only loops back (no
        // ROUTE_FLAG_RENDER) is routing, which MODIFY_AUDIO_ROUTING allows: the audio policy
        // matches every player of the uid to it whatever its usage or capture policy.
        Object built = rules.getMethod("build").invoke(rule);
        AudioFormat format = new AudioFormat.Builder()
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(48000)
                .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                .build();
        Class<?> mixes = Class.forName("android.media.audiopolicy.AudioMix$Builder");
        Object mix = mixes.getConstructor(built.getClass()).newInstance(built);
        mixes.getMethod("setFormat", AudioFormat.class).invoke(mix, format);
        mixes.getMethod("setRouteFlags", int.class).invoke(mix, 2 /* ROUTE_FLAG_LOOP_BACK */);
        Object audioMix = mixes.getMethod("build").invoke(mix);
        Class<?> policies = Class.forName("android.media.audiopolicy.AudioPolicy$Builder");
        Object policy = policies.getConstructor(Context.class).newInstance(context);
        policies.getMethod("addMix", audioMix.getClass()).invoke(policy, audioMix);
        Object audioPolicy = policies.getMethod("build").invoke(policy);
        int registered = (Integer) AudioManager.class.getMethod("registerAudioPolicy", audioPolicy.getClass())
                .invoke(audio, audioPolicy);
        if (registered != 0) {
            log("display " + id + ": no sound policy (" + registered + ")");
            return null;
        }
        // Kept at once: from here a failure must unregister it, or that uid's sound stays looped
        // back to a recorder nobody reads, the app mute until the helper ends.
        d.policy = audioPolicy;
        ParcelFileDescriptor[] pipe;
        AudioRecord record;
        try {
            record = (AudioRecord) audioPolicy.getClass().getMethod("createAudioRecordSink", audioMix.getClass())
                    .invoke(audioPolicy, audioMix);
            d.record = record;
            record.startRecording();
            pipe = ParcelFileDescriptor.createPipe();
        } catch (Exception e) {
            log("display " + id + ": its sound could not be taken: " + e);
            stopSound(d);
            throw e;
        }
        ParcelFileDescriptor write = pipe[1];
        Thread pump = new Thread(() -> pump(id, record, write), "sound " + id);
        pump.setDaemon(true);
        pump.start();
        log("display " + id + ": the sound of uid " + uid + " goes to the room");
        return pipe[0];
    }

    /** So much is waited for at the least, in bytes: 5 ms of 16-bit stereo at 48 kHz. */
    static final int SOUND_LEAST = 48000 / 200 * 4;
    /** So much is taken at a time at the most: 40 ms. */
    static final int SOUND_MOST = 48000 / 25 * 4;
    /** Silence longer than this is not handed on, in bytes: a tenth of a second. */
    static final int SOUND_QUIET = 48000 / 10 * 4;

    /**
     * Hand the recorder's sound down the pipe as it comes: what is there as soon as there is a little
     * of it -- it waited for 20 ms at a time before (2026-12-24), every sound of a phone app with it.
     * The recorder is read until there are {@link #SOUND_LEAST} bytes, then for whatever else it has
     * then without waiting: as often as Android's mixer hands it a period, and never in a loop that
     * finds nothing. Silence -- what the loop-back gives while the app plays nothing -- goes on for
     * a tenth of a second and then no more, until there is sound again: the room is not woken by it,
     * and its output can rest. (This thread is: the recorder's silence comes in real time. Not
     * recording while the app has no player would spare that too, at the cost of a sound's
     * beginning while the recorder starts: not done.) Once, after the first second of sound, how it
     * came is said: how often it was read and how much at a time.
     */
    void pump(int id, AudioRecord record, ParcelFileDescriptor write) {
        byte[] chunk = new byte[SOUND_MOST];
        int quiet = 0;
        long reads = 0, bytes = 0, firstSound = 0;
        boolean said = false;
        try (java.io.OutputStream out = new ParcelFileDescriptor.AutoCloseOutputStream(write)) {
            while (true) {
                int n = record.read(chunk, 0, SOUND_LEAST, AudioRecord.READ_BLOCKING);
                if (n < 0) break;
                int more = record.read(chunk, n, chunk.length - n, AudioRecord.READ_NON_BLOCKING);
                if (more > 0) n += more;
                if (n == 0) continue;
                boolean silent = true;
                for (int at = 0; at < n && silent; at++) silent = chunk[at] == 0;
                quiet = silent ? quiet + n : 0;
                if (quiet > SOUND_QUIET) continue;
                out.write(chunk, 0, n);
                if (!said && !silent) {
                    long now = android.os.SystemClock.elapsedRealtime();
                    if (firstSound == 0) firstSound = now;
                    reads++;
                    bytes += n;
                    if (now - firstSound >= 1000) {
                        said = true;
                        log("display " + id + ": its sound is read " + reads + " times in its first second, "
                                + (bytes / reads / 4) + " frames at a time (the recorder holds "
                                + record.getBufferSizeInFrames() + ")");
                    }
                }
            }
        } catch (Exception gone) {
            // The app closed its end, or the recorder was stopped.
        }
    }

    void stopSound(Display d) {
        if (d.record != null) {
            try {
                d.record.stop();
            } catch (Exception ignored) {
                // Already.
            }
            d.record.release();
            d.record = null;
        }
        if (d.policy != null) {
            try {
                AudioManager.class.getMethod("unregisterAudioPolicy", d.policy.getClass()).invoke(audio, d.policy);
            } catch (Exception e) {
                log("display " + d.id + ": " + e);
            }
            d.policy = null;
        }
    }

    /**
     * Start an app's activity ("package/class") on a display, as its launcher icon does; or, with
     * {@code uri}, as viewing that file (Spatiand's own content address, which the app has
     * already granted the activity's package to read: the shell may not grant it).
     */
    int launch(int id, String component, String uri, String type) throws Exception {
        ComponentName name = ComponentName.unflattenFromString(component);
        if (name == null) throw new IllegalArgumentException("not a component: " + component);
        Intent intent = uri == null
                ? new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
                        .addFlags(Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
                : new Intent(Intent.ACTION_VIEW).setDataAndType(android.net.Uri.parse(uri), type);
        intent.setComponent(name).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        Bundle options = android.app.ActivityOptions.makeBasic().setLaunchDisplayId(id).toBundle();
        Method start = null;
        for (Method m : activityManager.getClass().getMethods()) {
            if (m.getName().equals("startActivityAsUser") && m.getParameterCount() == 11) start = m;
        }
        if (start == null) throw new NoSuchMethodException("startActivityAsUser");
        int result = (Integer) start.invoke(activityManager, null, "com.android.shell", intent, null, null, null,
                0, 0, null, options, /* the current user */ -2);
        log("launched " + component + " on display " + id + ": " + result);
        return result;
    }

    /** How many tasks are on a display; -1 if that could not be found out. */
    int tasksOn(int id) {
        try {
            Method all = activityTaskManager.getClass().getMethod("getAllRootTaskInfosOnDisplay", int.class);
            Object list = all.invoke(activityTaskManager, id);
            return ((java.util.List<?>) list).size();
        } catch (Exception e) {
            return -1;
        }
    }

    /**
     * The task changes after which the apps' displays are looked at again: a task made, ended,
     * moved to another display, to the front or the back, or its activities changed (one started
     * inside it, as a sign-in or payment screen is). Not its picture, orientation or the recents.
     */
    static final java.util.Set<String> TASK_CHANGES = new java.util.HashSet<>(java.util.Arrays.asList(
            "onTaskStackChanged", "onTaskCreated", "onTaskRemoved", "onTaskRemovalStarted", "onTaskMovedToFront",
            "onTaskMovedToBack", "onTaskDisplayChanged", "onTaskFocusChanged", "onTaskDescriptionChanged",
            "onActivityRestartAttempt"));

    /** The task stack listener, registered while there is a display to look at; null otherwise. */
    Object tasksListener;

    /**
     * Be told of the tasks' changes while there is a display (the shell may register an
     * ITaskStackListener), and not otherwise. Under the helper's lock, from create and release.
     */
    void watchTasks(boolean on) {
        try {
            if (on && tasksListener == null) {
                Object l = new Listener("android.app.ITaskStackListener", (name, data) -> {
                    if (TASK_CHANGES.contains(name)) tasksChanged();
                }).asInterface();
                activityTaskManager.getClass().getMethod("registerTaskStackListener",
                        Class.forName("android.app.ITaskStackListener")).invoke(activityTaskManager, l);
                tasksListener = l;
            } else if (!on && tasksListener != null) {
                Object l = tasksListener;
                tasksListener = null;
                activityTaskManager.getClass().getMethod("unregisterTaskStackListener",
                        Class.forName("android.app.ITaskStackListener")).invoke(activityTaskManager, l);
                events.removeCallbacks(lookAtDisplays);
                events.removeCallbacks(lookAgain);
            }
        } catch (Exception e) {
            Throwable cause = e instanceof java.lang.reflect.InvocationTargetException ? e.getCause() : e;
            log("cannot be told of the tasks: " + cause);
        }
    }

    final Runnable lookAtDisplays = this::lookAtDisplays;
    final Runnable lookAgain = this::lookAtDisplays;

    /**
     * A task changed: the displays looked at at once (a burst of changes, as a start makes, is one
     * look), and once more a second after the last of them. A task's change comes before its new
     * window has drawn and is visible, which is what the look for a hidden picture reads; nothing
     * says when it has. A window that turns FLAG_SECURE within an activity, with no task change, is
     * not noticed until the next one: it is drawn black in the room meanwhile, never shown.
     */
    void tasksChanged() {
        events.removeCallbacks(lookAtDisplays);
        events.post(lookAtDisplays);
        events.removeCallbacks(lookAgain);
        events.postDelayed(lookAgain, 1000);
    }

    /**
     * Tell the app when a display it shows has no app left on it (closed from inside), and when
     * an app there begins or stops hiding its picture. On the events thread, after a task changed;
     * until 2026-12-11 every second while a display existed, with dumpsys every two.
     */
    void lookAtDisplays() {
        Display[] now;
        synchronized (this) {
            now = displays.values().toArray(new Display[0]);
        }
        if (now.length == 0) return;
        java.util.Set<Integer> secure = secureDisplays();
        for (Display d : now) {
            // Its app is on the glasses: it has not stopped hiding its picture.
            if (d.lent.length > 0) continue;
            boolean is = secure.contains(d.id);
            if (is != d.secure) {
                d.secure = is;
                log("display " + d.id + (is ? " hides its picture" : " shows its picture again"));
                tell(TOLD_SECURE, d.id, is ? 1 : 0);
            }
        }
        for (Display d : now) {
            // Lent to the glasses, its display has no task on it, and its app is not closed:
            // told empty, the room closed its window and let the display go within a second
            // of lending it, and there was nowhere to give the app back to.
            if (d.lent.length > 0) continue;
            int tasks = tasksOn(d.id);
            // Lent between the look above and this one.
            if (d.lent.length > 0) continue;
            if (tasks > 0) {
                d.hadTask = true;
            } else if (tasks == 0 && d.hadTask) {
                d.hadTask = false;
                log("display " + d.id + " has no app left on it");
                tell(TOLD_EMPTY, d.id);
            }
        }
    }

    /**
     * The displays a visible FLAG_SECURE window is on: Android draws such a window black in a
     * picture of a display that is not SECURE, which ours cannot be. From dumpsys, which reads
     * every window's display and flags; no call an app may make says this.
     */
    java.util.Set<Integer> secureDisplays() {
        java.util.Set<Integer> found = new java.util.HashSet<>();
        try {
            Process dump = new ProcessBuilder("dumpsys", "window", "windows").redirectErrorStream(true).start();
            java.io.BufferedReader lines = new java.io.BufferedReader(new java.io.InputStreamReader(dump.getInputStream()));
            int display = -1;
            boolean secure = false, visible = false;
            for (String line; (line = lines.readLine()) != null; ) {
                if (line.startsWith("  Window #")) {
                    if (secure && visible && display >= 0) found.add(display);
                    display = -1;
                    secure = visible = false;
                    continue;
                }
                String t = line.trim();
                int at = t.indexOf("mDisplayId=");
                if (at >= 0) {
                    int end = at + 11;
                    while (end < t.length() && Character.isDigit(t.charAt(end))) end++;
                    try {
                        display = Integer.parseInt(t.substring(at + 11, end));
                    } catch (NumberFormatException ignored) {
                        // Not this line's.
                    }
                }
                if (t.startsWith("fl=") && (" " + t.substring(3) + " ").contains(" SECURE ")) secure = true;
                if (t.startsWith("isVisible=true") || t.contains(" isVisible=true")) visible = true;
            }
            if (secure && visible && display >= 0) found.add(display);
            dump.waitFor();
        } catch (Exception e) {
            log("could not read the windows: " + e);
        }
        return found;
    }

    /**
     * The app on one display moved to another, task and all: onto the glasses' display for an
     * app shown flat, and back. On the glasses, XREAL's placeholder -- put up by its framework
     * whenever their display is added, as it is on each change of mode -- is taken down, or it
     * would cover the app (`xreal_preview_update`, docs/beam-pro.md); the room's own picture
     * covers it otherwise.
     *
     * <p>The tasks taken off one of the apps' own displays are remembered as lent, by their ids:
     * that display is not watched for being empty meanwhile, and they are brought back to it
     * from wherever they are by then -- the glasses' display they were put on, the one that
     * replaced it when the glasses were plugged in again, or the phone's, where Android puts a
     * display's tasks when it goes.
     */
    void moveTask(int from, int to) throws Exception {
        Display source, home;
        synchronized (this) {
            source = displays.get(from);
            home = displays.get(to);
        }
        int[] ids;
        if (home != null && home.lent.length > 0) {
            ids = home.lent;
        } else if (source != null && source.lent.length > 0) {
            ids = source.lent;
        } else {
            Method all = activityTaskManager.getClass().getMethod("getAllRootTaskInfosOnDisplay", int.class);
            java.util.List<?> tasks = (java.util.List<?>) all.invoke(activityTaskManager, from);
            ids = new int[tasks.size()];
            for (int i = 0; i < ids.length; i++) {
                Object task = tasks.get(i);
                ids[i] = task.getClass().getField("taskId").getInt(task);
            }
        }
        // Before the first of them leaves, so the watcher never finds the display just empty.
        if (source != null) source.lent = ids;
        Method move = activityTaskManager.getClass().getMethod("moveRootTaskToDisplay", int.class, int.class);
        for (int id : ids) {
            try {
                move.invoke(activityTaskManager, id, to);
                log("task " + id + " from display " + from + " to " + to);
            } catch (Exception e) {
                // Closed while it was away, or there already.
                Throwable cause = e instanceof java.lang.reflect.InvocationTargetException ? e.getCause() : e;
                log("task " + id + " not moved to display " + to + ": " + cause);
            }
        }
        // Back home: watched again, and found empty if the app was closed while it was away --
        // looked at now, as nothing moved that would say so.
        if (home != null) {
            home.lent = new int[0];
            tasksChanged();
        }
        if (home == null) {
            Process placeholder = new ProcessBuilder("settings", "put", "system", "xreal_preview_update", "stop")
                    .redirectErrorStream(true).start();
            placeholder.waitFor();
        }
    }

    // --- the clipboard ---

    android.content.ClipboardManager clipboard;

    /**
     * Android's clipboard as the shell's: the shell may read it while another app has the focus
     * (READ_CLIPBOARD_IN_BACKGROUND), which Spatiand may not (PhoneClipboard).
     */
    synchronized android.content.ClipboardManager clipboard() throws Exception {
        if (clipboard == null) {
            Context c = context();
            clipboard = android.content.ClipboardManager.class.getConstructor(Context.class, android.os.Handler.class)
                    .newInstance(c, new android.os.Handler(Looper.getMainLooper()));
        }
        return clipboard;
    }

    boolean clipWatched;

    /**
     * Tell the app whenever the clipboard changes, one way: the shell is told even while another
     * app has the focus, and the app is not, so it would otherwise have to ask (it asked every
     * 0.4 s until 2026-12-09). Once, on the first attach; told on the main thread's Looper.
     */
    synchronized void watchClipboard() {
        if (clipWatched) return;
        try {
            clipboard().addPrimaryClipChangedListener(() -> tell(TOLD_CLIP, 0));
            clipWatched = true;
        } catch (Exception e) {
            log("cannot watch the clipboard: " + e);
        }
    }

    /** When the clip on the clipboard was put there; 0 for none. Reading this shows no toast. */
    long clipStamp() throws Exception {
        android.content.ClipDescription d = clipboard().getPrimaryClipDescription();
        return d == null ? 0 : d.getTimestamp();
    }

    /**
     * The clipboard's text; null for none, or a clip that is not text. One marked sensitive, a
     * password copied in a password manager, only when it is asked for as one ({@code secret}):
     * when something pastes it (PhoneClipboard).
     */
    String clipText(boolean secret) throws Exception {
        if (PhoneClipboard.sensitive(clipboard().getPrimaryClipDescription()) != secret) return null;
        android.content.ClipData clip = clipboard().getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) return null;
        // Another clip may have been put there since.
        if (PhoneClipboard.sensitive(clip.getDescription()) != secret) return null;
        android.content.ClipData.Item item = clip.getItemAt(0);
        CharSequence text = item.getText();
        if (text == null && item.getHtmlText() != null) {
            text = android.text.Html.fromHtml(item.getHtmlText(), android.text.Html.FROM_HTML_MODE_LEGACY);
        }
        return text == null ? null : text.toString();
    }

    // --- Bluetooth ---

    /**
     * What Android keeps for the system and the shell may do, for the room's Bluetooth page
     * (Radios): connect a paired device ("connect", every profile it has), let go of it
     * ("disconnect"), forget it ("forget"), switch Bluetooth ("on", "off"). Android's answer:
     * 0 when done or under way.
     */
    int bluetooth(String op, String address) throws Exception {
        if (op.equals("on") || op.equals("off")) {
            Process p = new ProcessBuilder("cmd", "bluetooth_manager", op.equals("on") ? "enable" : "disable")
                    .redirectErrorStream(true).start();
            String said = new String(p.getInputStream().readAllBytes()).trim();
            int exit = p.waitFor();
            log("bluetooth " + op + ": " + exit + (said.isEmpty() ? "" : " " + said));
            return exit;
        }
        Context c = context();
        java.lang.reflect.Constructor<android.bluetooth.BluetoothManager> make =
                android.bluetooth.BluetoothManager.class.getDeclaredConstructor(Context.class);
        make.setAccessible(true);
        android.bluetooth.BluetoothAdapter adapter = make.newInstance(c).getAdapter();
        if (adapter == null) return -1;
        android.bluetooth.BluetoothDevice device = adapter.getRemoteDevice(address);
        int result;
        switch (op) {
            case "connect":
                result = (Integer) android.bluetooth.BluetoothDevice.class.getMethod("connect").invoke(device);
                break;
            case "disconnect":
                result = (Integer) android.bluetooth.BluetoothDevice.class.getMethod("disconnect").invoke(device);
                break;
            case "forget":
                result = (Boolean) android.bluetooth.BluetoothDevice.class.getMethod("removeBond").invoke(device) ? 0 : 1;
                break;
            default:
                return -1;
        }
        log("bluetooth " + op + " " + address + ": " + result);
        return result;
    }

    // --- a notification pressed in the room ---

    /**
     * Send a notification's intent (the app hands it over) with what it opens put on one of the
     * room's displays: only the display's owner may start an app there, and that is this.
     */
    int sendIntent(int display, android.app.PendingIntent intent) throws Exception {
        if (intent == null) return -1;
        android.app.ActivityOptions options = android.app.ActivityOptions.makeBasic().setLaunchDisplayId(display);
        try {
            options.setPendingIntentBackgroundActivityStartMode(android.app.ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOWED);
        } catch (NoSuchMethodError old) {
            // Before Android 14 there was nothing to allow.
        }
        intent.send(context(), 0, null, null, null, null, options.toBundle());
        log("sent " + intent.getCreatorPackage() + "'s notification to display " + display);
        return 0;
    }

    // --- Spatiand's own input method ---

    static final String DEFAULT_IME = "default_input_method";
    static final String ENABLED_IMES = "enabled_input_methods";
    static final String IME_SUBTYPE = "selected_input_method_subtype";

    /** The room's display Spatiand's input method was last selected for; -1 for none. */
    volatile int imeDisplay = -1;

    /**
     * Select Spatiand's input method ({@code RoomInput}) for text the room types into the app on
     * one of its displays that no key of Android's makes (an emoji, CJK). Android gives an input
     * method only the focused window of the focused display, so that display is made the
     * focused one first; and the buddy's own input method, its subtype and whether Spatiand's
     * was enabled are kept in {@link #IME_BEFORE}, for {@link #imeOff} to put back. As the
     * Settings app selects one: in the secure settings Android's input method service watches,
     * which the shell may write.
     *
     * <p>Answers 1 + 2 when nothing had to change (Spatiand's was selected, and the display was
     * the focused one), less when something did and the input method will be told of the field
     * anew, and -1 for a display that is not one of the room's.
     */
    synchronized int imeOn(int display) throws Exception {
        if (!displays.containsKey(display)) return -1;
        int said = 0;
        if (focusedDisplay() == display) {
            said |= 2;
        } else {
            activityTaskManager.getClass().getMethod("focusTopTask", int.class).invoke(activityTaskManager, display);
        }
        String current = secure(DEFAULT_IME);
        if (IME.equals(current)) {
            said |= 1;
        } else {
            String enabled = secure(ENABLED_IMES);
            boolean was = hasIme(enabled, IME);
            String subtype = secure(IME_SUBTYPE);
            java.util.Properties before = new java.util.Properties();
            before.setProperty("default", current == null ? "" : current);
            before.setProperty("subtype", subtype == null ? "" : subtype);
            before.setProperty("enabled", was ? "yes" : "no");
            File part = new File(IME_BEFORE.getPath() + ".part");
            try (java.io.FileOutputStream out = new java.io.FileOutputStream(part)) {
                before.store(out, "the buddy's input method, given back when Spatiand's is not needed");
            }
            // The shell's alone, as everything it keeps in /data/local/tmp should be.
            part.setReadable(false, false);
            part.setWritable(false, false);
            part.setReadable(true, true);
            part.setWritable(true, true);
            if (!part.renameTo(IME_BEFORE)) throw new java.io.IOException("could not keep " + IME_BEFORE);
            if (!was) putSecure(ENABLED_IMES, enabled == null || enabled.isEmpty() ? IME : enabled + ":" + IME);
            putSecure(DEFAULT_IME, IME);
            log("Spatiand's input method selected for display " + display);
        }
        imeDisplay = display;
        return said;
    }

    /**
     * Give the buddy's own input method back, if Spatiand's was selected for the room: its
     * subtype first (Android takes the subtype from it as the method changes), then the method,
     * and Spatiand's taken off the enabled ones unless it was on them before. Left as it is if
     * something else was selected since. The record is kept when this fails, to be tried again
     * on the next occasion -- at the latest the next helper's start.
     */
    synchronized void imeOff(String why) {
        imeDisplay = -1;
        if (!IME_BEFORE.exists()) return;
        try {
            java.util.Properties before = new java.util.Properties();
            try (java.io.FileInputStream in = new java.io.FileInputStream(IME_BEFORE)) {
                before.load(in);
            }
            if (IME.equals(secure(DEFAULT_IME))) {
                putSecure(IME_SUBTYPE, emptyAsNull(before.getProperty("subtype")));
                putSecure(DEFAULT_IME, emptyAsNull(before.getProperty("default")));
            }
            if (!"yes".equals(before.getProperty("enabled"))) {
                String enabled = secure(ENABLED_IMES);
                String without = withoutIme(enabled, IME);
                if (enabled != null && !enabled.equals(without)) putSecure(ENABLED_IMES, without);
            }
            IME_BEFORE.delete();
            log("the buddy's own input method is back: " + why);
        } catch (Exception e) {
            Throwable cause = e instanceof java.lang.reflect.InvocationTargetException ? e.getCause() : e;
            log("could not give the buddy's input method back (" + why + "): " + cause);
        }
    }

    /**
     * Whether a text field of {@code pkg} that the input method has been given is one on this
     * room's display: the display is the focused one -- the only one whose window Android gives
     * an input method -- and that package has an activity on it. So text meant for an app in
     * the room never goes into a field on the phone's own screen.
     */
    boolean imeTarget(int display, String pkg) throws Exception {
        synchronized (this) {
            if (!displays.containsKey(display)) return false;
        }
        if (pkg == null || focusedDisplay() != display) return false;
        Method all = activityTaskManager.getClass().getMethod("getAllRootTaskInfosOnDisplay", int.class);
        for (Object task : (java.util.List<?>) all.invoke(activityTaskManager, display)) {
            for (String field : new String[] {"topActivity", "baseActivity"}) {
                Object name = task.getClass().getField(field).get(task);
                if (name instanceof ComponentName && pkg.equals(((ComponentName) name).getPackageName())) return true;
            }
        }
        return false;
    }

    /** The display of the focused task, which Android's input methods serve; -1 for none. */
    int focusedDisplay() throws Exception {
        Object info = activityTaskManager.getClass().getMethod("getFocusedRootTaskInfo").invoke(activityTaskManager);
        return info == null ? -1 : info.getClass().getField("displayId").getInt(info);
    }

    static String emptyAsNull(String s) {
        return s == null || s.isEmpty() ? null : s;
    }

    /** Whether an enabled_input_methods list ("id;subtype;subtype:id...") names this method. */
    static boolean hasIme(String list, String ime) {
        return list != null && !list.equals(withoutIme(list, ime));
    }

    static String withoutIme(String list, String ime) {
        if (list == null) return null;
        StringBuilder kept = new StringBuilder();
        for (String entry : list.split(":")) {
            if (entry.isEmpty() || entry.split(";", 2)[0].equals(ime)) continue;
            if (kept.length() > 0) kept.append(':');
            kept.append(entry);
        }
        return kept.toString();
    }

    /** A secure setting, read as the shell through the settings provider. */
    String secure(String name) throws Exception {
        Bundle reply = settings("GET_secure", name, new Bundle());
        return reply == null ? null : reply.getString("value");
    }

    /** A secure setting written as the shell (WRITE_SECURE_SETTINGS); null takes it away. */
    void putSecure(String name, String value) throws Exception {
        Bundle extras = new Bundle();
        extras.putString("value", value);
        settings(value == null ? "DELETE_secure" : "PUT_secure", name, extras);
    }

    /** One call on the settings provider, for the phone's user, as `settings` itself makes it. */
    Bundle settings(String method, String name, Bundle extras) throws Exception {
        extras.putInt("_user", 0);
        Binder token = new Binder();
        Object holder = activityManager.getClass().getMethod("getContentProviderExternal",
                String.class, int.class, IBinder.class, String.class).invoke(activityManager, "settings", 0, token, TAG);
        if (holder == null) throw new IllegalStateException("no settings provider");
        try {
            Object provider = holder.getClass().getField("provider").get(holder);
            AttributionSource source = new AttributionSource.Builder(android.os.Process.myUid())
                    .setPackageName("com.android.shell").build();
            return (Bundle) provider.getClass().getMethod("call", AttributionSource.class, String.class,
                    String.class, String.class, Bundle.class).invoke(provider, source, "settings", method, name, extras);
        } finally {
            activityManager.getClass().getMethod("removeContentProviderExternalAsUser",
                    String.class, IBinder.class, int.class).invoke(activityManager, "settings", token, 0);
        }
    }

    // --- input ---

    /** A finger, as a touchscreen's, on a display: for an app shown flat on the glasses. */
    void touch(int display, int action, float x, float y, long downTime) throws Exception {
        long now = SystemClock.uptimeMillis();
        MotionEvent event = MotionEvent.obtain(downTime > 0 ? downTime : now, now, action, x, y, 0);
        event.setSource(InputDevice.SOURCE_TOUCHSCREEN);
        inject(event, display);
        event.recycle();
    }

    void inject(InputEvent event, int display) throws Exception {
        setDisplayId.invoke(event, display);
        injectInputEvent.invoke(inputManager, event, 0 /* ASYNC */);
    }

    void motion(int display, int action, int buttons, int actionButton, float x, float y, float vscroll,
            float hscroll, long downTime) throws Exception {
        MotionEvent.PointerProperties[] properties = {new MotionEvent.PointerProperties()};
        properties[0].id = 0;
        properties[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        coords[0].x = x;
        coords[0].y = y;
        coords[0].pressure = buttons != 0 ? 1f : 0f;
        coords[0].size = 1f;
        if (action == MotionEvent.ACTION_SCROLL) {
            coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, vscroll);
            coords[0].setAxisValue(MotionEvent.AXIS_HSCROLL, hscroll);
        }
        long now = SystemClock.uptimeMillis();
        MotionEvent event = MotionEvent.obtain(downTime > 0 ? downTime : now, now, action, 1, properties, coords,
                0, buttons, 1f, 1f, 0, 0, InputDevice.SOURCE_MOUSE, 0);
        if (actionButton != 0) {
            MotionEvent.class.getMethod("setActionButton", int.class).invoke(event, actionButton);
        }
        inject(event, display);
        event.recycle();
    }

    void key(int display, int action, int keyCode, int meta, long downTime) throws Exception {
        long now = SystemClock.uptimeMillis();
        KeyEvent event = new KeyEvent(downTime > 0 ? downTime : now, now, action, keyCode, 0, meta,
                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, KeyEvent.FLAG_FROM_SYSTEM, InputDevice.SOURCE_KEYBOARD);
        inject(event, display);
    }

    /**
     * Text typed into a display's focused window, as the keys Android's virtual keyboard makes it
     * with; a letter with an accent that no key makes alone, as its accent's dead key and then
     * the letter (é as the acute accent and e), which a text field puts together as it does from
     * a keyboard. What no key makes -- an emoji, CJK -- is left out: only its length is logged,
     * never the text, which may be a password.
     */
    void text(int display, String text) throws Exception {
        KeyEvent[] events = keysFor(characters, text);
        if (events == null) {
            log("no keys type the " + text.length() + " character(s) asked on display " + display);
            return;
        }
        for (KeyEvent e : events) inject(e, display);
    }

    /**
     * The keys that type {@code text} on {@code characters}, as they are or as dead keys; null when
     * no key makes some of it. Also what the app asks before it hands text to its input method
     * instead ({@code RoomInput}).
     */
    static KeyEvent[] keysFor(KeyCharacterMap characters, String text) {
        KeyEvent[] events = characters.getEvents(text.toCharArray());
        return events != null ? events : deadKeys(characters, text);
    }

    /** The keys for text taken apart into letters and their accents, accents first; or null. */
    static KeyEvent[] deadKeys(KeyCharacterMap characters, String text) {
        String apart = java.text.Normalizer.normalize(text, java.text.Normalizer.Form.NFD);
        if (apart.equals(text)) return null;
        java.util.List<KeyEvent> all = new java.util.ArrayList<>();
        int i = 0;
        while (i < apart.length()) {
            int letter = i++;
            int marks = i;
            while (i < apart.length() && Character.getType(apart.charAt(i)) == Character.NON_SPACING_MARK) i++;
            for (int m = marks; m < i; m++) {
                KeyEvent[] accent = characters.getEvents(new char[] {apart.charAt(m)});
                if (accent == null) return null;
                java.util.Collections.addAll(all, accent);
            }
            KeyEvent[] base = characters.getEvents(new char[] {apart.charAt(letter)});
            if (base == null) return null;
            java.util.Collections.addAll(all, base);
        }
        return all.toArray(new KeyEvent[0]);
    }
}
