package id.prasetya.spatiand;

import android.app.Activity;
import android.app.PendingIntent;
import android.app.Presentation;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.hardware.display.DisplayManager;
import android.hardware.input.InputManager;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbManager;
import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.os.Bundle;
import android.os.CombinedVibration;
import android.os.VibrationEffect;
import android.os.VibratorManager;
import android.view.InputDevice;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Log;
import android.view.Display;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.WindowManager;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.Spinner;
import android.widget.TextView;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * The phone: the Beam Pro's controller for the session on the glasses, and the owner of what
 * Android only gives an activity -- the glasses' display and their USB.
 *
 * The session is the Deck's own compositor (crates/spatiand-android); this is its controller:
 *
 *   top      the sound's way out and way in, small, side by side
 *   middle   the touch area: the Deck's left pad
 *   bottom   back (B), settings (STEAM: the HUD), ⋯ (the launcher), and Android's keyboard,
 *            last, so that the button that brings it up and the one that puts it away -- the
 *            same one, sitting just above it -- are under the same thumb
 *
 * and, without a place on the screen, the orange key as recentre and the phone itself,
 * pointed, as the right pad. The glasses' display comes and goes -- switching them to 3D removes it and
 * adds a double-width one -- so their window is put back whenever an XREAL display appears.
 */
public class MainActivity extends Activity implements SensorEventListener {
    static final String TAG = "spatiand";
    static final String ACTION_USB = "id.prasetya.spatiand.USB";
    /** The Beam Pro's orange key, as the framework rebroadcasts it while glasses are on. */
    static final String ORANGE_DOWN = "XREAL.switchMode.down";
    static final String ORANGE_UP = "XREAL.switchMode.up";
    /** Bumped when the bundled keyboard layouts change, so they are unpacked again: XKB_DATA in
     * third_party/xkbcommon/source.sh. */
    static final String XKB_VERSION = "xkb-data 2.48-1";

    final Handler ui = new Handler(Looper.getMainLooper());
    TextView status;
    TouchArea touch;
    Spinner output, input;
    Presentation presentation;
    /** The glasses' window when it is an overlay, above XREAL's placeholder. */
    SurfaceView overlay;
    WindowManager overlayManager;
    int presentationDisplay = -1;
    UsbDeviceConnection connection;
    /**
     * The USB name of the glasses {@code connection} is open on. Plugging them in is heard up to
     * three times -- the registered receiver, the manifest's {@code Plugged} starting this
     * activity again, and its own intent filter -- and each opened them anew: the room let go of
     * them and set them up a second time. A re-plug gets a new name, so a stale connection is
     * still replaced.
     */
    String connectionName;
    SensorManager sensors;
    /** Each gamepad's gyro listener, so it can be let go of when the pad goes. */
    final Map<Integer, SensorEventListener> padGyros = new HashMap<>();

    /** The activity while it exists, for what reaches it from the room's threads (Shell). */
    static volatile MainActivity running;

    /** An app was installed, removed or changed: the launcher's list is made again. */
    final BroadcastReceiver packagesChanged = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            Shell.listApps(context);
        }
    };

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        running = this;
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        Native.configDir(getFilesDir().getPath(), getCacheDir().getPath());
        Native.xkbDir(unpackLayouts());
        unpackIcons();
        unpackAsset("default.sofa", new File(getFilesDir(), "default.sofa"));
        new Thread(this::unpackSpatiMesh, "unpack-spatimesh").start();
        File movies = getExternalFilesDir(android.os.Environment.DIRECTORY_MOVIES);
        if (movies != null) Native.recordingsDir(movies.getPath());
        Native.deviceName(deviceName());
        // What was said of a room that stopped is over with the next one.
        getSystemService(android.app.NotificationManager.class).cancel(AdbStarter.ROOM_NOTIFICATION);
        Native.begin();
        keepWifiAwake();
        Battery.watch(this);
        Volume.watch(this);
        MicUse.watch(this);
        // The phone's clipboard joined to the room's, and its notifications on the room's card.
        PhoneClipboard.start(this);
        Notices.rebind(this);

        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setBackgroundColor(Color.rgb(9, 10, 14));
        column.setPadding(24, 72, 24, 24);

        // The sound's way out and way in: small, as the rest of the screen is the pad.
        LinearLayout sound = new LinearLayout(this);
        output = new Spinner(this);
        input = new Spinner(this);
        sound.addView(output, new LinearLayout.LayoutParams(0, -2, 1));
        sound.addView(input, new LinearLayout.LayoutParams(0, -2, 1));
        column.addView(sound, new LinearLayout.LayoutParams(-1, -2));

        status = new TextView(this);
        status.setTextColor(Color.rgb(150, 158, 175));
        status.setTextSize(12);
        column.addView(status, new LinearLayout.LayoutParams(-1, -2));

        touch = new TouchArea(this);
        // The touch area, and over it, while there are no glasses, the reminder to plug them in.
        android.widget.FrameLayout middle = new android.widget.FrameLayout(this);
        middle.addView(touch, new android.widget.FrameLayout.LayoutParams(-1, -1));
        reminder = new TextView(this);
        // The Deck's waiting screen, worded by the same code (Native.waiting): no brand written here.
        reminder.setText(Native.waiting(false));
        reminder.setTextColor(Color.rgb(222, 228, 240));
        reminder.setTextSize(18);
        reminder.setGravity(android.view.Gravity.CENTER);
        reminder.setBackgroundColor(Color.rgb(9, 10, 14));
        middle.addView(reminder, new android.widget.FrameLayout.LayoutParams(-1, -1));
        column.addView(middle, new LinearLayout.LayoutParams(-1, 0, 1));

        LinearLayout bar = new LinearLayout(this);
        bar.setGravity(android.view.Gravity.CENTER_VERTICAL);
        bar.setPadding(0, 24, 0, 8);
        addSpread(bar, pressable(RoundButton.Icon.BACK, 2));
        addSpread(bar, pressable(RoundButton.Icon.SETTINGS, 0));
        addSpread(bar, pressable(RoundButton.Icon.MENU, 1));
        keys = new RoundButton(this, RoundButton.Icon.KEYBOARD);
        keys.setOnClickListener(v -> {
            buzz(0);
            touch.toggleKeyboard();
        });
        addSpread(bar, keys);
        column.addView(bar, new LinearLayout.LayoutParams(-1, -2));
        // Whether Android's keyboard is up, to draw the button that puts it away. The window
        // is resized above the keyboard, so that button sits just over it.
        column.getViewTreeObserver().addOnGlobalLayoutListener(() -> {
            android.view.WindowInsets insets = column.getRootWindowInsets();
            boolean up = insets != null && insets.isVisible(android.view.WindowInsets.Type.ime());
            keys.setIcon(up ? RoundButton.Icon.KEYBOARD_HIDE : RoundButton.Icon.KEYBOARD);
        });

        // A button for each access Android grants only on a Settings page, while it is missing.
        allows = new LinearLayout(this);
        allows.setOrientation(LinearLayout.VERTICAL);
        column.addView(allows, new LinearLayout.LayoutParams(-1, -2));
        setContentView(column);
        fillSoundPickers();

        registerReceiver(usbPermission, new IntentFilter(ACTION_USB), Context.RECEIVER_NOT_EXPORTED);
        // While running, plugging in is heard here too.
        registerReceiver(usbAttached, new IntentFilter(UsbManager.ACTION_USB_DEVICE_ATTACHED),
                Context.RECEIVER_EXPORTED);
        registerReceiver(usbDetached, new IntentFilter(UsbManager.ACTION_USB_DEVICE_DETACHED),
                Context.RECEIVER_EXPORTED);
        IntentFilter orange = new IntentFilter(ORANGE_DOWN);
        orange.addAction(ORANGE_UP);
        // From the framework alone (it is services.jar that sends it): a sender must hold a
        // permission only the system and the shell have, or any app could recentre the room.
        registerReceiver(orangeKey, orange, "android.permission.INJECT_EVENTS", null,
                Context.RECEIVER_EXPORTED);
        getSystemService(DisplayManager.class).registerDisplayListener(displays, ui);
        // The phone's own apps for the room's launcher, again whenever one comes or goes.
        Shell.init(this);
        Shell.listApps(this);
        IntentFilter packages = new IntentFilter(Intent.ACTION_PACKAGE_ADDED);
        packages.addAction(Intent.ACTION_PACKAGE_REMOVED);
        packages.addAction(Intent.ACTION_PACKAGE_CHANGED);
        packages.addDataScheme("package");
        registerReceiver(packagesChanged, packages, Context.RECEIVER_EXPORTED);

        sensors = getSystemService(SensorManager.class);
        if (checkSelfPermission(android.Manifest.permission.RECORD_AUDIO)
                != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            // Asked once; a host only gets the microphone when one of its apps is listening.
            requestPermissions(new String[] {android.Manifest.permission.RECORD_AUDIO}, 1);
        }
        // Bluetooth for SpatiMesh's pages, through its own socket (BluetoothBridge).
        BluetoothBridge.start(this);
        InputManager inputs = getSystemService(InputManager.class);
        inputs.registerInputDeviceListener(padsListener, ui);
        for (int id : inputs.getInputDeviceIds()) padsListener.onInputDeviceAdded(id);
        showOnGlasses();
        takeGlasses(true);
        showReminder();
        ui.post(refresh);
        startBuzzer();
        startRumbler();
    }

    /**
     * What the phone is called, for the room's list of machines, pairing with hosts and SpatiKey:
     * the name Settings gives it ("Device name"), or its model. Android's host name is
     * "localhost", which names nothing.
     */
    String deviceName() {
        String name = Settings.Global.getString(getContentResolver(), Settings.Global.DEVICE_NAME);
        if (name == null || name.trim().isEmpty()) name = android.os.Build.MODEL;
        return name == null ? "" : name.trim();
    }

    // ------------------------------------------------------------------ leaving

    boolean leaving;

    /**
     * "Leave Spatiand", chosen in the room, as the Deck returns to its desktop: the room has let go
     * of the glasses already (back to 2D, crates/.../mod.rs return_to_desktop), and now the app
     * closes and its process ends. With the process go every window: the phone's apps' displays
     * (the helper lets go of them when this process ends), Spatiand's own apps (its children,
     * which Android ends with it), the room itself. The next start is a new session from nothing.
     */
    void leave() {
        if (leaving) return;
        leaving = true;
        Log.i(TAG, "leaving Spatiand");
        Notices.unbind();
        // A moment for the room to put the glasses back in 2D before their USB is closed.
        ui.postDelayed(() -> {
            closeGlassesWindow();
            finishAndRemoveTask();
            // A recording going was stopped with the room: its file is finished (the encoder's
            // last pictures waited for, up to 3 s) before the process ends, not cut off. Off the
            // main thread; the process ends after it either way, at least as late as before.
            new Thread(() -> {
                long since = android.os.SystemClock.uptimeMillis();
                Native.finishRecordings(4000);
                long left = 500 - (android.os.SystemClock.uptimeMillis() - since);
                if (left > 0) android.os.SystemClock.sleep(left);
                android.os.Process.killProcess(android.os.Process.myPid());
            }, "leaving").start();
        }, 600);
    }

    /**
     * The room has ended by itself: the graphics driver would show nothing any more, or a fault.
     * Said where it stays to be read -- a notification that opens Spatiand again -- or, where the
     * buddy lets Spatiand send none, on the phone's screen for a moment; and the app closes as on
     * leaving, rather than stand there with no room in it and black glasses.
     */
    void roomStopped() {
        if (leaving) return;
        Log.e(TAG, "the room has stopped; closing Spatiand");
        AdbStarter.roomStopped(this);
        leave();
    }

    // ------------------------------------------------------------------ recordings

    /**
     * Move a finished recording from the app's own storage to Movies/Spatiand, where a gallery
     * and a computer plugged in find it. Android lets an app write there only through its media
     * store, and a recording is hundreds of megabytes: copied on a thread of its own. One that
     * could not be handed over stays in the app's storage and is tried again when the session
     * next starts (record.rs, publish_leftovers).
     */
    void publish(String path) {
        new Thread(() -> {
            File from = new File(path);
            boolean picture = path.endsWith(".png");
            android.content.ContentResolver resolver = getContentResolver();
            android.net.Uri uri = null;
            // **Whatever the media store throws ends here**, not the app with the room and every
            // window in it: with the storage full -- which is what stops a recording by itself, and
            // hands it over then -- or not there, it answers with an exception, at any of these.
            try {
                android.content.ContentValues values = new android.content.ContentValues();
                values.put(android.provider.MediaStore.MediaColumns.DISPLAY_NAME, from.getName());
                values.put(android.provider.MediaStore.MediaColumns.MIME_TYPE, picture ? "image/png" : "video/x-matroska");
                values.put(android.provider.MediaStore.MediaColumns.RELATIVE_PATH,
                        picture ? "Pictures/Spatiand" : "Movies/Spatiand");
                values.put(android.provider.MediaStore.MediaColumns.IS_PENDING, 1);
                uri = resolver.insert(picture
                        ? android.provider.MediaStore.Images.Media.getContentUri(android.provider.MediaStore.VOLUME_EXTERNAL_PRIMARY)
                        : android.provider.MediaStore.Video.Media.getContentUri(android.provider.MediaStore.VOLUME_EXTERNAL_PRIMARY),
                        values);
                if (uri == null) throw new java.io.IOException("the media store would not take it");
                try (InputStream in = new java.io.FileInputStream(from);
                     OutputStream out = resolver.openOutputStream(uri)) {
                    byte[] buffer = new byte[1 << 20];
                    int n;
                    while ((n = in.read(buffer)) > 0) out.write(buffer, 0, n);
                }
                values.clear();
                values.put(android.provider.MediaStore.MediaColumns.IS_PENDING, 0);
                // Only what the gallery has now is taken away here: its row gone meanwhile (a cleaner
                // app's doing), nothing is updated, and this is the recording's only copy.
                if (resolver.update(uri, values, null, null) < 1) {
                    throw new java.io.IOException("it is no longer in the media store");
                }
            } catch (Exception e) {
                Log.w(TAG, "recording: could not hand over " + from.getName() + " (" + e + "); it stays at " + path
                        + " and is tried again when Spatiand next starts");
                try {
                    if (uri != null) resolver.delete(uri, null, null);
                } catch (Exception gone) {
                    Log.w(TAG, "recording: " + gone);
                }
                return;
            }
            from.delete();
            Log.i(TAG, from.getName() + " is in " + (picture ? "Pictures" : "Movies") + "/Spatiand");
        }, "spatiand-publish").start();
    }

    // ------------------------------------------------------------------ the phone's own buzz

    android.os.Vibrator phoneMotor;

    /** Buzz the phone: 0 a click, 1 a tick, 2 an alert. As the Deck's pads buzz under a thumb. */
    void buzz(int feel) {
        if (phoneMotor == null) {
            phoneMotor = getSystemService(VibratorManager.class).getDefaultVibrator();
        }
        if (!phoneMotor.hasVibrator()) return;
        VibrationEffect effect;
        switch (feel) {
            case 1: effect = VibrationEffect.createPredefined(VibrationEffect.EFFECT_TICK); break;
            case 2: effect = VibrationEffect.createPredefined(VibrationEffect.EFFECT_DOUBLE_CLICK); break;
            default: effect = VibrationEffect.createPredefined(VibrationEffect.EFFECT_CLICK); break;
        }
        phoneMotor.vibrate(effect);
    }

    static boolean buzzerStarted;

    /**
     * A thread that waits on the session for buzzes: a key's is felt as the key goes down. One
     * for the process, buzzing through whichever activity there is: one for each activity made
     * shared the buzzes with those of the activities before it.
     */
    static synchronized void startBuzzer() {
        if (buzzerStarted) return;
        buzzerStarted = true;
        Thread t = new Thread(() -> {
            while (true) {
                int feel = Native.nextBuzz();
                MainActivity now = running;
                if (feel >= 0 && now != null) now.buzz(feel);
            }
        }, "spatiand-buzz");
        t.setDaemon(true);
        t.start();
    }

    /**
     * A change the manifest says is the activity's own to take, which is all of them: a keyboard
     * or a pad coming or going, the dark theme, the font's size, the language. Nothing here is
     * made from any of them but the two texts' size, so the activity stays -- and with it the
     * glasses' window and their USB, which being made again let go of and took back: the
     * glasses went black and back to 2D whenever a Bluetooth keyboard or pad connected or slept.
     */
    @Override
    public void onConfigurationChanged(android.content.res.Configuration config) {
        super.onConfigurationChanged(config);
        Log.i(TAG, "configuration changed: " + config);
        if (status != null) status.setTextSize(12);
        if (reminder != null) reminder.setTextSize(18);
        // A keyboard's trackpad or a pad's touchpad that came with it is captured.
        capturePadTouchpad();
    }

    RoundButton keys;
    TextView reminder;

    // ------------------------------------------------- what Android grants only on its own pages

    /**
     * An access Android has no question for: an app may only open its page in Settings, where
     * the owner turns it on. android/setup.sh grants them from a computer; a phone set up before
     * it did (All files access and child processes came in October) was never asked, so the
     * phone asks for itself: once each, and a button stays for each while it is missing.
     */
    static final class Access {
        /** button: null where the app cannot tell it is done, so it is asked once and no more. */
        final String name, button, title, message, page;
        final java.util.function.BooleanSupplier granted;

        Access(String name, String button, String title, String message, String page,
                java.util.function.BooleanSupplier granted) {
            this.name = name;
            this.button = button;
            this.title = title;
            this.message = message;
            this.page = page;
            this.granted = granted;
        }
    }

    /** A system property, as getprop gives it to an app; "" if it cannot be read. */
    static String systemProperty(String name) {
        try {
            Process p = new ProcessBuilder("/system/bin/getprop", name).redirectErrorStream(true).start();
            byte[] out = p.getInputStream().readAllBytes();
            p.waitFor();
            return new String(out).trim();
        } catch (Exception e) {
            return "";
        }
    }

    LinearLayout allows;
    android.app.AlertDialog asking;

    Access[] accesses() {
        return new Access[] {
            new Access("overlay", "Allow drawing over XREAL's placeholder",
                    "Let Spatiand draw over XREAL's placeholder",
                    "XREAL puts a placeholder on the glasses over every other app's picture. "
                            + "Android lets Spatiand's picture sit above it only if Spatiand may "
                            + "display over other apps.\n\nOn the next page, turn on \"Allow "
                            + "display over other apps\".",
                    Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                    () -> Settings.canDrawOverlays(this)),
            new Access("files", "Allow Spatiand's apps to see the phone's files",
                    "Let Spatiand's apps see the phone's files",
                    "SpatiMesh saves downloads in the phone's Download folder and its file "
                            + "chooser shows the phone's storage; SpatiShelf and Spatiand's other "
                            + "apps open and save the phone's files. Android gives this only on its "
                            + "own page, with no question an app can ask.\n\nOn the next page, turn "
                            + "on \"Allow access to manage all files\".",
                    Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                    android.os.Environment::isExternalStorageManager),
            // Developer options' switch is a system property any app may read; android/setup.sh's
            // is a global setting no app may, so done that way it is still asked, once.
            new Access("child-processes", null,
                    "Let Spatiand's apps keep their processes",
                    "Each of Spatiand's apps, and each SpatiMesh tab, is a process of its own, "
                            + "started by Spatiand. Android stops such processes once there are more "
                            + "than 32 across all apps: an app or a tab closes.\n\nIn Developer options, "
                            + "turn on \"Disable child process restrictions\". If android/setup.sh "
                            + "has been run from a computer since October 14, it is on already.",
                    Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS,
                    () -> "false".equals(systemProperty(
                            "persist.sys.fflag.override.settings_enable_monitor_phantom_procs"))),
            new Access("notifications", "Show the phone's notifications in the glasses",
                    "Show the phone's notifications in the glasses",
                    "A notification that comes while you wear the glasses is shown on a small card "
                            + "in the room, as on the Deck and the Mac, and pressing the card opens "
                            + "it there. Android lets an app see notifications only once you allow it "
                            + "on its own page.\n\nOn the next page, turn on Spatiand.",
                    Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS,
                    () -> Notices.allowed(this)),
        };
    }

    /** Spatiand's own page in Settings for this access, or the list of apps if it has none. */
    void openAccess(Access a) {
        if (a.page.equals(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS)) {
            try {
                startActivity(new Intent(a.page).putExtra(Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME,
                        Notices.component(this).flattenToString()));
            } catch (android.content.ActivityNotFoundException none) {
                startActivity(new Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS));
            }
            return;
        }
        try {
            startActivity(new Intent(a.page, android.net.Uri.parse("package:" + getPackageName())));
        } catch (android.content.ActivityNotFoundException none) {
            startActivity(new Intent(a.page.equals(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION)
                    ? Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION : a.page));
        }
    }

    /** At every return to the phone: a button for each missing access, the first never asked asked. */
    void askForAccess() {
        allows.removeAllViews();
        android.content.SharedPreferences asked = getSharedPreferences("asked", MODE_PRIVATE);
        Access ask = null;
        for (Access a : accesses()) {
            // One without a button is only ever asked once: nothing to look at after that.
            if (a.button == null && asked.getBoolean(a.name, false)) continue;
            if (a.granted.getAsBoolean()) continue;
            if (a.button != null) {
                Button b = new Button(this);
                b.setText(a.button);
                b.setOnClickListener(v -> openAccess(a));
                allows.addView(b, new LinearLayout.LayoutParams(-1, -2));
            }
            if (ask == null && !asked.getBoolean(a.name, false)) ask = a;
        }
        // The phone's own apps in the room need Spatiand's shell helper, which Spatiand starts
        // through Wireless debugging once it has paired with it (AdbStarter).
        if (!AdbStarter.paired(this)) {
            Button pair = new Button(this);
            pair.setText("Let Spatiand open the phone's apps in the room");
            pair.setOnClickListener(v -> AdbStarter.beginPairing(this));
            allows.addView(pair, new LinearLayout.LayoutParams(-1, -2));
        } else {
            AdbStarter.start(this, true);
        }
        // A phone whose glasses still go to XREAL's Nebula at every plug-in: one set up with the
        // app alone, not android/setup.sh from a computer.
        if (AdbStarter.nebulaTakes(this)) {
            Button take = new Button(this);
            take.setText("Give the glasses to Spatiand");
            take.setOnClickListener(v -> AdbStarter.askToTakeGlasses(this));
            allows.addView(take, new LinearLayout.LayoutParams(-1, -2));
        }
        if (ask == null || asking != null) return;
        Access a = ask;
        Log.i(TAG, "asking for " + a.name);
        asked.edit().putBoolean(a.name, true).apply();
        asking = new android.app.AlertDialog.Builder(this)
                .setTitle(a.title)
                .setMessage(a.message)
                .setPositiveButton("Open Settings", (d, w) -> openAccess(a))
                .setNegativeButton("Not now", null)
                .setOnDismissListener(d -> asking = null)
                .show();
    }

    /** Show the reminder to plug the glasses in while they are not. */
    void showReminder() {
        if (connection != null) hadGlasses = true;
        if (reminder == null) return;
        // "Glasses disconnected", with the windows still open, once there have been some.
        if (connection == null) reminder.setText(Native.waiting(hadGlasses));
        reminder.setVisibility(connection == null ? View.VISIBLE : View.GONE);
    }

    /** Glasses have been in this session: unplugged, the screen says so, as the Deck's does. */
    boolean hadGlasses;

    /** A cell of the bar, each as wide as the others, with the button centred in it. */
    void addSpread(LinearLayout bar, View button) {
        LinearLayout cell = new LinearLayout(this);
        cell.setGravity(android.view.Gravity.CENTER);
        cell.addView(button);
        bar.addView(cell, new LinearLayout.LayoutParams(0, -2, 1));
    }

    /** A bottom-bar button that is held as long as the finger is on it, as a Deck button is. */
    View pressable(RoundButton.Icon icon, int which) {
        RoundButton b = new RoundButton(this, icon);
        b.setOnTouchListener((v, e) -> {
            if (flatFrom >= 0) {
                // Lent flat: ⋯ gives the glasses back to the room, B is the app's Back.
                if (e.getActionMasked() == MotionEvent.ACTION_UP) {
                    buzz(0);
                    if (which == 1) {
                        endFlat();
                    } else if (which == 2 && flatOn >= 0) {
                        Shell.appKey(flatOn, 0, android.view.KeyEvent.KEYCODE_BACK, 0, 0);
                        Shell.appKey(flatOn, 1, android.view.KeyEvent.KEYCODE_BACK, 0, 0);
                    }
                }
                return true;
            }
            if (e.getActionMasked() == MotionEvent.ACTION_DOWN) {
                Native.button(which, true);
                buzz(0);
                v.setPressed(true);
            } else if (e.getActionMasked() == MotionEvent.ACTION_UP
                    || e.getActionMasked() == MotionEvent.ACTION_CANCEL) {
                Native.button(which, false);
                v.setPressed(false);
            }
            return true;
        });
        return b;
    }

    /**
     * WiFi without its power saving, from the session's start to its end, as the Deck's room has
     * it (crates/spatiand/src/wifi_awake.rs). Saving power, the phone's WiFi sleeps between
     * beacons and takes packets in bursts: the picture and the sound from a host arrived late and
     * all at once -- the sound ran dry three times in ten seconds with the output itself never
     * late -- and the latency was felt more here than on the Deck.
     *
     * Android has it in force only while WiFi is connected, the phone's screen is on and
     * Spatiand is the app in front, and looks to that itself: the screen stays on while this
     * activity is in front (FLAG_KEEP_SCREEN_ON), and with the phone locked, or another app in
     * front on it, WiFi saves power again until Spatiand is back. WIFI_MODE_FULL_HIGH_PERF, which
     * held with the screen dark, is no way round that: from Android 14 on it is this same lock.
     */
    android.net.wifi.WifiManager.WifiLock wifiLock;

    void keepWifiAwake() {
        wifiLock = getSystemService(android.net.wifi.WifiManager.class).createWifiLock(
                android.net.wifi.WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "spatiand");
        wifiLock.setReferenceCounted(false);
        wifiLock.acquire();
    }

    @Override
    protected void onResume() {
        super.onResume();
        askForAccess();
        // Reading notifications allowed just now, on its page: listening from now on.
        Notices.rebind(this);
        // "Display over other apps" allowed just now, on its page: the glasses' picture goes
        // above XREAL's placeholder at once.
        if (presentation != null && Settings.canDrawOverlays(this)) {
            closeGlassesWindow();
            showOnGlasses();
        }
        // The game rotation vector: no magnetometer, so no swing near a speaker or a desk lamp;
        // its yaw is its own, which the session aligns with the head at every recentre.
        Sensor rotation = sensors.getDefaultSensor(Sensor.TYPE_GAME_ROTATION_VECTOR);
        if (rotation != null) sensors.registerListener(this, rotation, SensorManager.SENSOR_DELAY_GAME);
    }

    @Override
    protected void onPause() {
        sensors.unregisterListener(this);
        super.onPause();
    }

    @Override
    public void onSensorChanged(SensorEvent e) {
        float[] q = new float[4];
        SensorManager.getQuaternionFromVector(q, e.values);
        // Android gives w, x, y, z.
        Native.rotation(q[1], q[2], q[3], q[0]);
    }

    @Override
    public void onAccuracyChanged(Sensor sensor, int accuracy) {}

    /** A gamepad, and not a keyboard whose media keys Android also calls a joystick. */
    static boolean isGamepad(int sources) {
        return (sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD;
    }

    static boolean fromPad(int source) {
        return (source & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                || (source & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
    }

    boolean padSeen, padKeySeen;
    /** The number pad's digits that went down as digits. */
    final java.util.Set<Integer> numpadDown = new java.util.HashSet<>();

    /** A gamepad's keys go to its pad; a keyboard's to the session, except the phone's own. */
    @Override
    public boolean dispatchKeyEvent(KeyEvent e) {
        int code = e.getKeyCode();
        if (!padKeySeen && fromPad(e.getSource())) {
            padKeySeen = true;
            Log.i(TAG, "pad key: first " + KeyEvent.keyCodeToString(code) + " from device "
                    + e.getDeviceId() + ", source 0x" + Integer.toHexString(e.getSource()));
        }
        // Android lets go of a pad's buttons itself as the pad leaves, and says that no hand did
        // (FLAG_CANCELED). Its guide button would have opened the settings: the pad has gone.
        if (code == KeyEvent.KEYCODE_BUTTON_MODE && fromPad(e.getSource())
                && e.getAction() == KeyEvent.ACTION_UP && e.isCanceled()) {
            Native.padGone(e.getDeviceId());
            return true;
        }
        if (fromPad(e.getSource()) && e.getAction() != KeyEvent.ACTION_MULTIPLE
                && Native.padButton(e.getDeviceId(), code, e.getAction() == KeyEvent.ACTION_DOWN)) {
            return true;
        }
        boolean system = code == KeyEvent.KEYCODE_VOLUME_UP || code == KeyEvent.KEYCODE_VOLUME_DOWN
                || code == KeyEvent.KEYCODE_BACK || code == KeyEvent.KEYCODE_HOME
                || code == 206 /* KEYCODE_3D_MODE: the orange key, the framework's */;
        boolean down = e.getAction() == KeyEvent.ACTION_DOWN;
        if (code >= KeyEvent.KEYCODE_NUMPAD_0 && code <= KeyEvent.KEYCODE_NUMPAD_9
                || code == KeyEvent.KEYCODE_NUMPAD_DOT) {
            // With Num Lock off Android itself makes these arrows, Home, End..., and says those
            // next; let go of as it went down, whatever Num Lock is by then.
            if (down && e.isNumLockOn()) numpadDown.add(code);
            else if (down || !numpadDown.remove(code)) system = true;
        }
        if (!system && e.getAction() != KeyEvent.ACTION_MULTIPLE
                && Native.key(code, down)) {
            return true;
        }
        return super.dispatchKeyEvent(e);
    }

    /** A gamepad's sticks, triggers and hat. */
    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent e) {
        if ((e.getSource() & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
                && e.getActionMasked() == MotionEvent.ACTION_MOVE) {
            float lt = Math.max(e.getAxisValue(MotionEvent.AXIS_LTRIGGER), e.getAxisValue(MotionEvent.AXIS_BRAKE));
            float rt = Math.max(e.getAxisValue(MotionEvent.AXIS_RTRIGGER), e.getAxisValue(MotionEvent.AXIS_GAS));
            Native.padAxes(e.getDeviceId(),
                    e.getAxisValue(MotionEvent.AXIS_X), e.getAxisValue(MotionEvent.AXIS_Y),
                    e.getAxisValue(MotionEvent.AXIS_Z), e.getAxisValue(MotionEvent.AXIS_RZ),
                    lt, rt,
                    e.getAxisValue(MotionEvent.AXIS_HAT_X), e.getAxisValue(MotionEvent.AXIS_HAT_Y));
            return true;
        }
        return super.dispatchGenericMotionEvent(e);
    }

    // ------------------------------------------------------------------ gamepads

    /**
     * A pad with a touchpad, a mouse, or a keyboard's trackpad: Android makes each a pointer on
     * the phone's screen unless the app captures it, and captured each moves the session's.
     */
    boolean anyPadTouchpad() {
        for (int id : getSystemService(InputManager.class).getInputDeviceIds()) {
            InputDevice d = InputDevice.getDevice(id);
            if (d != null && d.isExternal()
                    && ((d.getSources() & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE
                        || (d.getSources() & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD)) {
                return true;
            }
        }
        return false;
    }

    /** A mouse's travel, buttons and wheel, captured: relative, every sample of the event. */
    boolean mouseEvent(MotionEvent e) {
        float dx = 0, dy = 0;
        for (int h = 0; h < e.getHistorySize(); h++) {
            dx += e.getHistoricalX(h);
            dy += e.getHistoricalY(h);
        }
        dx += e.getX();
        dy += e.getY();
        Native.mouse(dx, dy, e.getButtonState(),
                e.getAxisValue(MotionEvent.AXIS_VSCROLL), e.getAxisValue(MotionEvent.AXIS_HSCROLL));
        return true;
    }

    /**
     * Take a pad's touchpad from Android's pointer: captured, it reports where the finger is,
     * which is the Deck's right trackpad. Only while this has focus, which is when it can be.
     */
    void capturePadTouchpad() {
        // Captured events go to the focused view, so the listener is the touch area's, and the
        // touch area keeps the focus (it is also where Android's keyboard types).
        View root = touch;
        if (!anyPadTouchpad() || !root.hasWindowFocus()) return;
        if (!root.isFocused()) root.requestFocus();
        root.setOnCapturedPointerListener((v, e) -> {
            if (!padSeen) {
                padSeen = true;
                Log.i(TAG, "pad touchpad: first event from " + e.getDevice());
            }
            InputDevice d = e.getDevice();
            if (d == null) return false;
            // By what the event is, not the device: Android merges a keyboard, its trackpad and
            // its media keys into one device, and media keys call themselves a joystick -- so a
            // keyboard's trackpad came from "a gamepad", and its travel was read as a pad's
            // touch positions. Travel is a mouse's; a touchpad's positions are a pad's only
            // on a real gamepad.
            if ((e.getSource() & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE) {
                return mouseEvent(e);
            }
            if (!isGamepad(d.getSources())) return false;
            InputDevice.MotionRange rx = d.getMotionRange(MotionEvent.AXIS_X, e.getSource());
            InputDevice.MotionRange ry = d.getMotionRange(MotionEvent.AXIS_Y, e.getSource());
            float w = rx != null ? rx.getRange() : 1920, h = ry != null ? ry.getRange() : 942;
            float x0 = rx != null ? rx.getMin() : 0, y0 = ry != null ? ry.getMin() : 0;
            int action = e.getActionMasked();
            boolean touched = action != MotionEvent.ACTION_UP && action != MotionEvent.ACTION_CANCEL
                    && e.getPointerCount() > 0;
            boolean clicked = (e.getButtonState() & MotionEvent.BUTTON_PRIMARY) != 0;
            // A second thumb came or went, and the first of those on may be another from here on:
            // said as a lift and a touch of its own, or the pointer leaps from one to the other.
            int at = 0;
            if (action == MotionEvent.ACTION_POINTER_DOWN || action == MotionEvent.ACTION_POINTER_UP) {
                if (action == MotionEvent.ACTION_POINTER_UP && e.getActionIndex() == 0) at = 1;
                Native.padTouch(e.getDeviceId(), (e.getX() - x0) / Math.max(1, w),
                        (e.getY() - y0) / Math.max(1, h), false, clicked);
            }
            Native.padTouch(e.getDeviceId(), (e.getX(at) - x0) / Math.max(1, w),
                    (e.getY(at) - y0) / Math.max(1, h), touched, clicked);
            return true;
        });
        root.requestPointerCapture();
    }

    @Override
    public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (focused) capturePadTouchpad();
        // Something may have been copied in another app while Spatiand had not the focus.
        if (focused) PhoneClipboard.changed();
    }

    final InputManager.InputDeviceListener padsListener = new InputManager.InputDeviceListener() {
        @Override
        public void onInputDeviceAdded(int id) {
            InputDevice d = InputDevice.getDevice(id);
            // A mouse or a trackpad arriving is captured too.
            if (d != null && !isGamepad(d.getSources())) {
                capturePadTouchpad();
                return;
            }
            if (d == null || padGyros.containsKey(id)) return;
            Log.i(TAG, "gamepad: " + d.getName());
            // Its own gyro, through its own sensors: what aims on the Deck's pads.
            SensorManager own = d.getSensorManager();
            Sensor gyro = own.getDefaultSensor(Sensor.TYPE_GYROSCOPE);
            if (gyro != null) {
                SensorEventListener listener = new SensorEventListener() {
                    @Override
                    public void onSensorChanged(SensorEvent e) {
                        // One still on its way when the pad went would bring it back.
                        if (padGyros.get(id) != this) return;
                        Native.padGyro(id, e.values[0], e.values[1], e.values[2]);
                    }

                    @Override
                    public void onAccuracyChanged(Sensor s, int accuracy) {}
                };
                own.registerListener(listener, gyro, SensorManager.SENSOR_DELAY_GAME);
                padGyros.put(id, listener);
            } else {
                padGyros.put(id, null);
            }
            capturePadTouchpad();
        }

        @Override
        public void onInputDeviceRemoved(int id) {
            if (padGyros.containsKey(id)) {
                padGyros.remove(id);
                Native.padGone(id);
            }
        }

        @Override
        public void onInputDeviceChanged(int id) {}
    };

    static boolean rumblerStarted;

    /**
     * A thread that waits on the session for a game's rumble, as the buzzer waits for buzzes:
     * it sleeps until a game asks, where a look every 30 ms on the UI thread was before. One for
     * the process, playing through whichever activity there is.
     */
    static synchronized void startRumbler() {
        if (rumblerStarted) return;
        rumblerStarted = true;
        Thread t = new Thread(() -> {
            while (true) {
                long r = Native.nextRumble();
                MainActivity now = running;
                if (r >= 0 && now != null) now.ui.post(() -> now.rumble(r));
            }
        }, "spatiand-rumble");
        t.setDaemon(true);
        t.start();
    }

    /**
     * A game's rumble, played on every pad that has motors, **until it is told otherwise**: the
     * room says it when it changes (spatiand-pad's poll_rumble), as to the Deck's motors, and one
     * held for longer than half a second stopped after that half second. The stop comes with the
     * game's own, with its host gone, and as the glasses go; onDestroy stops it too. On the UI
     * thread.
     */
    void rumble(long r) {
        int strong = (int) ((r >> 16) & 0xffff), weak = (int) (r & 0xffff);
        int amplitude = Math.max(strong, weak) / 257;
        for (int id : padGyros.keySet()) {
            InputDevice d = InputDevice.getDevice(id);
            if (d == null) continue;
            VibratorManager motors = d.getVibratorManager();
            if (amplitude == 0) {
                motors.cancel();
            } else {
                motors.vibrate(CombinedVibration.createParallel(VibrationEffect.createWaveform(
                        new long[] {1000}, new int[] {Math.max(1, Math.min(255, amplitude))}, 0)));
            }
        }
    }

    /**
     * The keyboard layouts the compositor's keyboard is made from, out of the APK and into the
     * app's files, once per version. See android/xkbcommon.
     */
    String unpackLayouts() {
        File root = new File(getFilesDir(), "xkb");
        File stamp = new File(root, ".version");
        try {
            if (stamp.exists() && new String(java.nio.file.Files.readAllBytes(stamp.toPath())).equals(XKB_VERSION)) {
                return root.getPath();
            }
            copyAssets("xkb", root);
            try (OutputStream out = new FileOutputStream(stamp)) {
                out.write(XKB_VERSION.getBytes());
            }
        } catch (Exception e) {
            Log.e(TAG, "could not unpack the keyboard layouts", e);
        }
        return root.getPath();
    }

    /** Which of the launcher's icons the app carries (android/build.sh): bumped when they change. */
    static final String ICONS_VERSION = "computer, network-server 1";

    /**
     * The launcher's own two icons, this machine's and another computer's, which on the Deck and
     * the Mac come from an icon theme and on Android from the APK (the Mac's, mac/icons): into
     * ~/.local/share/icons, which the room searches as every platform's (spatiand-platform's
     * icons.rs). Without them the launcher drew each computer's initial.
     */
    void unpackIcons() {
        File root = new File(getFilesDir(), ".local/share/icons");
        File stamp = new File(root, ".version");
        try {
            if (stamp.exists() && new String(java.nio.file.Files.readAllBytes(stamp.toPath())).equals(ICONS_VERSION)) {
                return;
            }
            copyAssets("icons", root);
            try (OutputStream out = new FileOutputStream(stamp)) {
                out.write(ICONS_VERSION.getBytes());
            }
        } catch (Exception e) {
            Log.e(TAG, "could not unpack the launcher's icons", e);
        }
    }

    /**
     * SpatiMesh's resources -- Chromium's .pak files, ICU's data, V8's snapshot, its fonts and its
     * launcher -- out of the APK into the app's files, again whenever they change (android/build.sh
     * stamps them). The program itself is in the APK's library folder, which holds libraries alone.
     * Until this is done, and in an APK built without Chromium, the launcher's SpatiMesh draws no pages.
     */
    void unpackSpatiMesh() {
        File root = new File(getFilesDir(), "spatimesh-chromium");
        File stamp = new File(root, ".version");
        String version;
        try (InputStream in = getAssets().open("spatimesh-chromium/version")) {
            version = new String(in.readAllBytes());
        } catch (Exception e) {
            return;
        }
        try {
            if (stamp.exists() && new String(java.nio.file.Files.readAllBytes(stamp.toPath())).equals(version)) return;
            // The stamp last, so that one cut short is done again.
            stamp.delete();
            root.mkdirs();
            for (String name : getAssets().list("spatimesh-chromium")) {
                if (!name.equals("version")) copyAssets("spatimesh-chromium/" + name, new File(root, name));
            }
            try (OutputStream out = new FileOutputStream(stamp)) {
                out.write(version.getBytes());
            }
            Log.i(TAG, "SpatiMesh unpacked: " + version.trim());
        } catch (Exception e) {
            Log.e(TAG, "could not unpack SpatiMesh", e);
        }
    }

    /**
     * One file out of the APK, once for each APK: it carries the time the app was installed or last
     * updated, so an update's own takes its place, and so does one an earlier Spatiand left half
     * written. Unpacked beside it and named when it is whole: the app may be ended at any moment.
     */
    void unpackAsset(String name, File to) {
        File part = new File(to.getPath() + ".part");
        try {
            // In whole seconds, as a file system may keep no more.
            long updated = getPackageManager().getPackageInfo(getPackageName(), 0).lastUpdateTime / 1000 * 1000;
            if (to.exists() && to.lastModified() / 1000 * 1000 == updated) return;
            try (InputStream in = getAssets().open(name); FileOutputStream out = new FileOutputStream(part)) {
                byte[] buffer = new byte[65536];
                for (int n; (n = in.read(buffer)) > 0; ) out.write(buffer, 0, n);
                // On the disk before it has the name: power lost in between leaves the old file, or none.
                out.getFD().sync();
            }
            if (!part.setLastModified(updated)) Log.w(TAG, name + " could not be dated; it is unpacked again next time");
            if (!part.renameTo(to)) throw new java.io.IOException("could not save " + to);
        } catch (Exception e) {
            Log.e(TAG, "could not unpack " + name, e);
            part.delete();
        }
    }

    void copyAssets(String from, File to) throws Exception {
        String[] names = getAssets().list(from);
        if (names == null || names.length == 0) {
            to.getParentFile().mkdirs();
            try (InputStream in = getAssets().open(from); OutputStream out = new FileOutputStream(to)) {
                byte[] buffer = new byte[16384];
                for (int n; (n = in.read(buffer)) > 0; ) out.write(buffer, 0, n);
            }
            return;
        }
        to.mkdirs();
        for (String name : names) copyAssets(from + "/" + name, new File(to, name));
    }

    /** What the phone can play to and listen with, as the pickers at the top list them. */
    AudioDeviceInfo[] outs = new AudioDeviceInfo[0], ins = new AudioDeviceInfo[0];
    /** The device chosen on each picker, by Android's id for it; 0 for Android's own choice. */
    int outputId, inputId;
    /** Told when a sound device comes or goes; let go of in onDestroy, or it keeps this activity. */
    android.media.AudioDeviceCallback soundWatcher;

    /**
     * The pickers at the top, filled with what the phone can play to and listen with, again
     * whenever a device comes or goes (a Bluetooth headset connecting), each keeping its choice
     * while its device is there. The room's settings show the same list ("Sound devices", as on
     * the Mac) and choose on these pickers (chooseAudio).
     */
    void fillSoundPickers() {
        AudioManager audio = getSystemService(AudioManager.class);
        if (soundWatcher == null) {
            soundWatcher = new android.media.AudioDeviceCallback() {
                @Override
                public void onAudioDevicesAdded(AudioDeviceInfo[] added) {
                    fillSoundPickers();
                }

                @Override
                public void onAudioDevicesRemoved(AudioDeviceInfo[] removed) {
                    fillSoundPickers();
                }
            };
            audio.registerAudioDeviceCallback(soundWatcher, ui);
        }
        outs = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS);
        ins = audio.getDevices(AudioManager.GET_DEVICES_INPUTS);
        fillPicker(output, outs, "Out");
        fillPicker(input, ins, "In");
        output.setSelection(positionOf(outs, outputId), false);
        input.setSelection(positionOf(ins, inputId), false);
        input.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                inputId = position == 0 || position > ins.length ? 0 : ins[position - 1].getId();
                Native.audioInput(inputId);
                sayAudioDevices();
            }

            @Override
            public void onNothingSelected(AdapterView<?> parent) {}
        });
        // The first entry is Android's own choice, which follows whatever is plugged in.
        output.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                outputId = position == 0 || position > outs.length ? 0 : outs[position - 1].getId();
                Native.audioOutput(outputId);
                sayAudioDevices();
            }

            @Override
            public void onNothingSelected(AdapterView<?> parent) {}
        });
        sayAudioDevices();
    }

    /** A device's place on its picker: after "automatic", or "automatic" if it has gone. */
    static int positionOf(AudioDeviceInfo[] devices, int id) {
        if (id == 0) return 0;
        for (int i = 0; i < devices.length; i++) {
            if (devices[i].getId() == id) return i + 1;
        }
        return 0;
    }

    static String soundName(AudioDeviceInfo d) {
        String name = d.getProductName() == null ? "" : d.getProductName().toString();
        return deviceKind(d.getType()) + (name.isEmpty() ? "" : " (" + name + ")");
    }

    void fillPicker(Spinner picker, AudioDeviceInfo[] devices, String what) {
        List<String> names = new ArrayList<>();
        names.add(what + ": automatic");
        for (AudioDeviceInfo d : devices) names.add(what + ": " + soundName(d));
        ArrayAdapter<String> adapter = new ArrayAdapter<>(this, android.R.layout.simple_spinner_item, names);
        adapter.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);
        picker.setAdapter(adapter);
    }

    /** The pickers' lists and choices, for the room's settings (Native.audioDevices). */
    void sayAudioDevices() {
        try {
            org.json.JSONArray list = new org.json.JSONArray();
            list.put(soundEntry(0, "Automatic", false, outputId == 0));
            for (AudioDeviceInfo d : outs) list.put(soundEntry(d.getId(), soundName(d), false, d.getId() == outputId));
            list.put(soundEntry(0, "Automatic", true, inputId == 0));
            for (AudioDeviceInfo d : ins) list.put(soundEntry(d.getId(), soundName(d), true, d.getId() == inputId));
            Native.audioDevices(list.toString());
        } catch (org.json.JSONException e) {
            Log.w(TAG, "sound devices: " + e);
        }
    }

    static org.json.JSONObject soundEntry(int id, String name, boolean input, boolean current)
            throws org.json.JSONException {
        return new org.json.JSONObject().put("id", id).put("name", name).put("input", input).put("current", current);
    }

    /** A sound device chosen in the room's settings: chosen here, which does the rest. */
    void chooseAudio(int id, boolean in) {
        Spinner picker = in ? input : output;
        picker.setSelection(positionOf(in ? ins : outs, id));
        sayAudioDevices();
    }

    static String deviceKind(int type) {
        switch (type) {
            case AudioDeviceInfo.TYPE_BUILTIN_SPEAKER: return "Speaker";
            case AudioDeviceInfo.TYPE_BUILTIN_EARPIECE: return "Earpiece";
            case AudioDeviceInfo.TYPE_BUILTIN_MIC: return "Microphone";
            case AudioDeviceInfo.TYPE_USB_DEVICE:
            case AudioDeviceInfo.TYPE_USB_HEADSET: return "Glasses / USB";
            case AudioDeviceInfo.TYPE_BLUETOOTH_A2DP:
            case AudioDeviceInfo.TYPE_BLUETOOTH_SCO:
            case AudioDeviceInfo.TYPE_BLE_HEADSET: return "Bluetooth";
            case AudioDeviceInfo.TYPE_WIRED_HEADPHONES:
            case AudioDeviceInfo.TYPE_WIRED_HEADSET: return "Headphones";
            default: return "Device " + type;
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        // Plugged in again while already running: taken if they are not held already (the
        // registered receiver usually has them by now; takeGlasses leaves them be then).
        if (UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(intent.getAction())) takeGlasses(true);
    }

    /**
     * One of Android's apps into the room, as its launcher does ("package/activity"): adb's way
     * to try an app there without the glasses' pointer. Asked through {@link ShellProvider},
     * which answers the shell user alone -- as extras on this activity's intent, which any app
     * on the phone may send, any app could open and click in another's window here.
     */
    void openAsked(String component) {
        String label = component;
        try {
            label = getPackageManager().getActivityInfo(android.content.ComponentName.unflattenFromString(component), 0)
                    .loadLabel(getPackageManager()).toString();
        } catch (Exception unknown) {
            // Its name, then.
        }
        Native.openApp(component, label);
    }

    @Override
    protected void onDestroy() {
        if (running == this) {
            running = null;
            // No room to show the phone's notifications in from here (swiped away, or closed by
            // Android): their listener is let go of, as it is on leaving. Bound, it kept the
            // process, and with it the room and its links to the hosts, running in the pocket for
            // good. An activity made later asks for it back (Notices.rebind, in onCreate).
            Notices.unbind();
        }
        endFlat();
        ui.removeCallbacks(refresh);
        if (soundWatcher != null) {
            getSystemService(AudioManager.class).unregisterAudioDeviceCallback(soundWatcher);
            soundWatcher = null;
        }
        getSystemService(InputManager.class).unregisterInputDeviceListener(padsListener);
        rumble(0);
        // Each pad's gyro stops reporting to an activity that is gone.
        for (Map.Entry<Integer, SensorEventListener> pad : padGyros.entrySet()) {
            InputDevice d = InputDevice.getDevice(pad.getKey());
            if (d != null && pad.getValue() != null) d.getSensorManager().unregisterListener(pad.getValue());
        }
        padGyros.clear();
        getSystemService(DisplayManager.class).unregisterDisplayListener(displays);
        unregisterReceiver(usbPermission);
        unregisterReceiver(usbAttached);
        unregisterReceiver(usbDetached);
        unregisterReceiver(orangeKey);
        unregisterReceiver(packagesChanged);
        closeGlassesWindow();
        Native.stop();
        if (connection != null) connection.close();
        if (wifiLock != null) wifiLock.release();
        super.onDestroy();
    }

    @Override
    public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        if (request == BluetoothBridge.PERMISSION_REQUEST) BluetoothBridge.permissionsAnswered();
        if (request == AdbStarter.NOTIFICATIONS_REQUEST) AdbStarter.notificationsAnswered(this);
    }

    // ------------------------------------------------------------------ an app, flat

    /**
     * The app on {@code flatFrom}'s display, lent the glasses flat (its note's button: an app
     * that hides its picture shows black in the room, and is seen only on a real screen); the
     * glasses' display it is on, once they are in mono; and its name, for the phone's screen.
     */
    int flatFrom = -1, flatOn = -1;
    String flatLabel = "";
    /** When the finger lent to the app went down, as its MotionEvents need. */
    long flatDown;

    /** Lend the glasses to the app on a display: the room lets go of them, they go mono. */
    void showFlat(int appDisplay, String label) {
        if (flatFrom >= 0 || glassesDisplay() == null) return;
        Log.i(TAG, "lending the glasses to " + label + ", flat");
        flatFrom = appDisplay;
        flatLabel = label;
        ui.post(refresh);
        Native.flat(true);
        closeGlassesWindow();
        lendWhenMono();
    }

    /**
     * Put the app on the glasses once their display is in mono: the switch takes their display
     * away and brings it back at 1920 wide, under a new id, and an app moved there before would
     * be put back on the phone with it. The stand-in display has no modes: at once.
     */
    void lendWhenMono() {
        if (flatFrom < 0 || flatOn >= 0) return;
        Display d = glassesDisplay();
        if (d == null) return;
        boolean standIn = STAND_IN.equals(d.getName());
        Display.Mode mode = d.getMode();
        if (!standIn && mode.getPhysicalWidth() >= 2 * mode.getPhysicalHeight()) return;
        flatOn = d.getDisplayId();
        Shell.moveApp(flatFrom, flatOn);
    }

    /** Give the glasses back to the room: the app back on its display, the room side by side. */
    void endFlat() {
        if (flatFrom < 0) return;
        Log.i(TAG, "the glasses are given back to the room");
        // Even with no glasses' display to take it from (unplugged meanwhile): the helper knows
        // the tasks it lent, and brings them back from wherever Android has put them.
        Shell.moveApp(flatOn, flatFrom);
        flatFrom = -1;
        flatOn = -1;
        ui.post(refresh);
        Native.flat(false);
        showOnGlasses();
    }

    /** Whether the lent app's finger is down. */
    boolean flatTouching;

    /**
     * The touch area as the lent app's touchscreen: the whole area its screen, and the first
     * finger to touch it its finger, until that one lifts.
     */
    boolean flatTouch(MotionEvent e, float w, float h) {
        if (flatFrom < 0) return false;
        Display d = flatOn >= 0 ? getSystemService(DisplayManager.class).getDisplay(flatOn) : null;
        if (d == null) return true;
        Display.Mode mode = d.getMode();
        int index = e.getActionIndex();
        boolean first = e.getPointerId(index) == 0;
        int action;
        switch (e.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                flatDown = android.os.SystemClock.uptimeMillis();
                flatTouching = true;
                action = MotionEvent.ACTION_DOWN;
                break;
            case MotionEvent.ACTION_MOVE:
                if (!flatTouching || (index = e.findPointerIndex(0)) < 0) return true;
                action = MotionEvent.ACTION_MOVE;
                break;
            case MotionEvent.ACTION_POINTER_UP:
                if (!flatTouching || !first) return true;
                flatTouching = false;
                action = MotionEvent.ACTION_UP;
                break;
            case MotionEvent.ACTION_UP:
                if (!flatTouching) return true;
                flatTouching = false;
                action = MotionEvent.ACTION_UP;
                break;
            case MotionEvent.ACTION_CANCEL:
                if (!flatTouching) return true;
                flatTouching = false;
                action = MotionEvent.ACTION_CANCEL;
                break;
            default:
                return true;
        }
        float x = e.getX(index) / w * mode.getPhysicalWidth(), y = e.getY(index) / h * mode.getPhysicalHeight();
        Shell.touch(flatOn, action, x, y, flatDown);
        return true;
    }

    // ------------------------------------------------------------------ the glasses' display

    /** The name tools/beam-stand-in gives the display it makes in the glasses' place. */
    static final String STAND_IN = "Spatiand stand-in glasses";

    Display glassesDisplay() {
        Display standIn = null;
        for (Display d : getSystemService(DisplayManager.class)
                .getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION)) {
            if (d.getDeviceProductInfo() != null
                    && String.valueOf(d.getDeviceProductInfo().getManufacturerPnpId()).contains("MRG")) {
                return d;
            }
            // A display standing in for the glasses, for testing the room on the Beam Pro with
            // none plugged in. Only the shell may make a public display, so no app can put one
            // here under this name; real glasses always win.
            if (STAND_IN.equals(d.getName())) standIn = d;
        }
        return standIn;
    }

    void showOnGlasses() {
        if (flatFrom >= 0) {
            // Lent to an app, flat: it goes there once their display is back in mono.
            lendWhenMono();
            return;
        }
        Display d = glassesDisplay();
        if (d == null) {
            Log.i(TAG, "no glasses display yet");
            return;
        }
        if (presentationDisplay == d.getDisplayId() && (overlay != null
                || (presentation != null && presentation.isShowing()))) {
            return;
        }
        closeGlassesWindow();
        presentationDisplay = d.getDisplayId();
        Native.standIn(STAND_IN.equals(d.getName()));
        // Above XREAL's placeholder if Android lets us, as an overlay; as a Presentation, under
        // whatever the placeholder does, if not.
        boolean above = Settings.canDrawOverlays(this);
        Context on = above
                ? createDisplayContext(d).createWindowContext(
                        WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY, null)
                : null;
        if (!above) presentation = new Presentation(this, d);
        SurfaceView view = new SurfaceView(above ? on : presentation.getContext());
        view.getHolder().addCallback(new SurfaceHolder.Callback() {
            @Override
            public void surfaceCreated(SurfaceHolder holder) {
                holder.getSurface().setFrameRate(d.getRefreshRate(),
                        android.view.Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE);
                Native.surface(holder.getSurface());
            }

            @Override
            public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {}

            @Override
            public void surfaceDestroyed(SurfaceHolder holder) {
                Native.surfaceGone();
            }
        });
        // The display may have gone between being found and here: it goes and comes back at each
        // change of the glasses' mode, and with a loose plug. Android then refuses the window by an
        // exception, which ended the app; the next display heard of is drawn on instead.
        try {
            putOnDisplay(view, on, d);
        } catch (WindowManager.InvalidDisplayException | WindowManager.BadTokenException gone) {
            Log.w(TAG, "the glasses' display would not take the window: " + gone);
            closeGlassesWindow();
            return;
        }
        Log.i(TAG, "on the glasses " + (above ? "above" : "under") + " XREAL's placeholder, display "
                + d.getDisplayId() + " " + d.getMode());
    }

    /** The glasses' window on their display: an overlay with {@code on}'s window manager, or the Presentation. */
    void putOnDisplay(SurfaceView view, Context on, Display d) {
        if (on != null) {
            WindowManager.LayoutParams attrs = new WindowManager.LayoutParams(
                    WindowManager.LayoutParams.MATCH_PARENT,
                    WindowManager.LayoutParams.MATCH_PARENT,
                    WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                    // Not NOT_TOUCHABLE: Android caps an untouchable overlay at 80% opacity, so
                    // the placeholder showed through. The glasses have no touch to take anyway.
                    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                            | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                            | WindowManager.LayoutParams.FLAG_FULLSCREEN,
                    PixelFormat.OPAQUE);
            attrs.preferredDisplayModeId = d.getMode().getModeId();
            overlayManager = on.getSystemService(WindowManager.class);
            overlayManager.addView(view, attrs);
            overlay = view;
        } else {
            presentation.setContentView(view);
            WindowManager.LayoutParams attrs = presentation.getWindow().getAttributes();
            attrs.preferredDisplayModeId = d.getMode().getModeId();
            presentation.getWindow().setAttributes(attrs);
            presentation.show();
        }
    }

    void closeGlassesWindow() {
        if (overlay != null) {
            try {
                overlayManager.removeViewImmediate(overlay);
            } catch (RuntimeException gone) {
                // Its display has gone already, and the window with it.
            }
            overlay = null;
        }
        if (presentation != null) {
            presentation.dismiss();
            presentation = null;
        }
        presentationDisplay = -1;
    }

    final DisplayManager.DisplayListener displays = new DisplayManager.DisplayListener() {
        @Override
        public void onDisplayAdded(int id) {
            showOnGlasses();
            // The glasses' display and their USB arrive together; whichever is heard first.
            if (connection == null) takeGlasses(false);
        }

        @Override
        public void onDisplayChanged(int id) {
            showOnGlasses();
        }

        @Override
        public void onDisplayRemoved(int id) {
            if (id == presentationDisplay) closeGlassesWindow();
            // The glasses' display going while lent: the switch to mono, or unplugged. Either
            // way the app is put on the next one, or comes back with the room.
            if (id == flatOn) flatOn = -1;
        }
    };

    // ------------------------------------------------------------------ the glasses' USB

    UsbDevice glassesDevice() {
        for (UsbDevice d : getSystemService(UsbManager.class).getDeviceList().values()) {
            if (Headsets.known(d.getVendorId(), d.getProductId())) return d;
        }
        return null;
    }

    /**
     * Open the glasses if Android lets us. {@code ask} is whether to ask for them when it does
     * not yet: only when the app was opened by hand with the glasses already in. On plugging in,
     * Android asks itself -- "Open Spatiand to handle XREAL Air?" -- and that question, unlike
     * ours, has an "Always" that makes the answer permanent. Asking here as well would put
     * ours, which lasts only until unplugging, in front of it every time.
     */
    void takeGlasses(boolean ask) {
        UsbDevice d = glassesDevice();
        if (d == null) {
            Log.i(TAG, "no glasses on USB");
            return;
        }
        Log.i(TAG, "glasses on USB: " + d.getDeviceName());
        UsbManager usb = getSystemService(UsbManager.class);
        if (!usb.hasPermission(d)) {
            if (!ask) {
                Log.i(TAG, "glasses on USB, waiting for Android to hand them over");
                return;
            }
            Intent reply = new Intent(ACTION_USB).setPackage(getPackageName());
            usb.requestPermission(d, PendingIntent.getBroadcast(this, 0, reply, PendingIntent.FLAG_MUTABLE));
            return;
        }
        if (connection != null && d.getDeviceName().equals(connectionName)) {
            Log.i(TAG, "the glasses are open already");
            return;
        }
        if (connection != null) {
            Native.stop();
            connection.close();
        }
        connection = usb.openDevice(d);
        if (connection == null) {
            connectionName = null;
            Log.w(TAG, "could not open the glasses");
            return;
        }
        connectionName = d.getDeviceName();
        Native.start(connection.getFileDescriptor());
        showReminder();
    }

    /**
     * Plugged in while running. Asked for here if Android has not handed them over: the app is
     * already in front, so its own question would only come after ours anyway.
     */
    final BroadcastReceiver usbAttached = new BroadcastReceiver() {
        @Override
        public void onReceive(Context c, Intent i) {
            if (connection == null) takeGlasses(true);
        }
    };

    /** Unplugged: let the session go of them, and ask for them back on the phone. */
    final BroadcastReceiver usbDetached = new BroadcastReceiver() {
        @Override
        public void onReceive(Context c, Intent i) {
            UsbDevice d = i.getParcelableExtra(UsbManager.EXTRA_DEVICE, UsbDevice.class);
            if (d == null || !Headsets.known(d.getVendorId(), d.getProductId())) return;
            Log.i(TAG, "glasses unplugged");
            if (connection != null) {
                Native.stop();
                connection.close();
                connection = null;
            }
            showReminder();
        }
    };

    final BroadcastReceiver usbPermission = new BroadcastReceiver() {
        @Override
        public void onReceive(Context c, Intent i) {
            if (i.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)) takeGlasses(false);
        }
    };

    final BroadcastReceiver orangeKey = new BroadcastReceiver() {
        @Override
        public void onReceive(Context c, Intent i) {
            // Recentre: the one thing wanted without looking, from anywhere. STEAM, the HUD,
            // has a button of its own on the bar.
            if (ORANGE_DOWN.equals(i.getAction())) {
                buzz(0);
                Native.recenter();
            }
        }
    };

    // ------------------------------------------------------------------ the phone's screen

    /**
     * The status line and any finished recording, when the room says one changed or one is
     * finished ({@code Shell.screenChanged}), and when an app is lent the glasses or given them
     * back; never on a timer (it looked every second until 2026-12-09).
     */
    final Runnable refresh = new Runnable() {
        @Override
        public void run() {
            status.setText(flatFrom >= 0
                    ? flatLabel + " is on the glasses, flat. Touch here to use it; B is Back, ⋯ returns to the room."
                    : Native.status());
            for (String recording = Native.takeRecording(); recording != null; recording = Native.takeRecording()) {
                publish(recording);
            }
        }
    };
}
