package id.prasetya.spatiand;

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.RemoteInput;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.drawable.Icon;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.os.Bundle;
import android.provider.Settings;
import android.util.Log;

import java.io.File;
import java.io.FileOutputStream;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.security.KeyPairGenerator;
import java.security.spec.RSAKeyGenParameterSpec;
import java.util.Collections;
import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;

/**
 * Spatiand starting its shell helper ({@link ShellHelper}) by itself, through the phone's own
 * Wireless debugging -- what Shizuku does for itself, done here so no other app is needed.
 *
 * <p>Once: the buddy opens Wireless debugging, taps "Pair device with pairing code" and types
 * the six digits into Spatiand's notification (Settings closes its dialog the moment it is left,
 * so the code cannot be typed into Spatiand's own screen). Spatiand pairs its own key with them.
 *
 * <p>Then, whenever the helper is not there and Wireless debugging is on, Spatiand connects with
 * that key and starts it. The adb protocol itself is crates/spatiand-adb, in libspatiand.so;
 * what is Android's -- finding adbd's ports, the key, the notification -- is here.
 *
 * <p>The helper lives as long as adbd does: Android stops everything adbd started when adbd
 * stops, which it does at a reboot, and when Wireless debugging goes off with USB debugging off.
 * Spatiand starts it again when it can.
 */
final class AdbStarter {
    static final String TAG = "spatiand";
    static final String CHANNEL = "shell-helper";
    static final int NOTIFICATION = 70;
    /** What is said of the room itself, apart from the helper's notification and its channel. */
    static final String ROOM_CHANNEL = "room";
    static final int ROOM_NOTIFICATION = 71;
    static final String ACTION_CODE = "id.prasetya.spatiand.PAIRING_CODE";
    static final String ACTION_AUTO = "id.prasetya.spatiand.HELPER_AUTO";
    static final String KEY_CODE = "code";
    static final String PAIRING = "_adb-tls-pairing._tcp";
    static final String CONNECT = "_adb-tls-connect._tcp";
    /** How Spatiand is listed under Wireless debugging's paired devices. */
    static final String NAME = "Spatiand";
    static final int NOTIFICATIONS_REQUEST = 41;

    private static volatile boolean starting;

    private AdbStarter() {}

    static SharedPreferences prefs(Context c) {
        return c.getSharedPreferences("adb", Context.MODE_PRIVATE);
    }

    static boolean paired(Context c) {
        return prefs(c).getBoolean("paired", false);
    }

    // --- Spatiand's key ---

    /** Spatiand's own adb key, made the first time: RSA 2048, PKCS#8, in the app's own files. */
    static synchronized String keyPath(Context c) throws Exception {
        File key = new File(c.getFilesDir(), "adbkey.der");
        if (!key.exists()) {
            KeyPairGenerator make = KeyPairGenerator.getInstance("RSA");
            make.initialize(new RSAKeyGenParameterSpec(2048, RSAKeyGenParameterSpec.F4));
            byte[] der = make.generateKeyPair().getPrivate().getEncoded();
            File part = new File(key.getPath() + ".part");
            try (FileOutputStream out = new FileOutputStream(part)) {
                out.write(der);
            }
            if (!part.renameTo(key)) throw new java.io.IOException("could not keep the key");
            Log.i(TAG, "made Spatiand's adb key");
        }
        return key.getPath();
    }

    // --- this phone's adbd ---

    /** This phone's own addresses, to tell its adbd from another phone's on the same network. */
    static Set<String> ownAddresses() {
        Set<String> mine = new HashSet<>();
        try {
            for (NetworkInterface i : Collections.list(NetworkInterface.getNetworkInterfaces())) {
                for (InetAddress a : Collections.list(i.getInetAddresses())) mine.add(plain(a));
            }
        } catch (Exception e) {
            Log.w(TAG, "no addresses: " + e);
        }
        return mine;
    }

    static String plain(InetAddress a) {
        String s = a.getHostAddress();
        int scope = s.indexOf('%');
        return scope < 0 ? s : s.substring(0, scope);
    }

    /**
     * Where Android's service discovery calls back: one thread for the life of the app. A thread
     * stopped when a search ended crashed the app (RejectedExecutionException on Android's
     * ConnectivityThread, 2026-11-09): discovery goes on calling back a moment after it is told
     * to stop.
     */
    static final ExecutorService DISCOVERY = Executors.newSingleThreadExecutor();

    /** The port of this phone's own service of {@code type}, or -1 if none was found in time. */
    static int findPort(Context c, String type, long timeoutMs) {
        NsdManager nsd = c.getSystemService(NsdManager.class);
        Set<String> mine = ownAddresses();
        CompletableFuture<Integer> found = new CompletableFuture<>();
        // Under its own lock with whether the search is over (`found`): what it is told of a moment
        // after it was stopped is not watched, or nothing would ever take that watch away.
        java.util.List<NsdManager.ServiceInfoCallback> watching = new java.util.ArrayList<>();
        NsdManager.DiscoveryListener listener = new NsdManager.DiscoveryListener() {
            @Override
            public void onServiceFound(NsdServiceInfo service) {
                NsdManager.ServiceInfoCallback watch = new NsdManager.ServiceInfoCallback() {
                    @Override
                    public void onServiceUpdated(NsdServiceInfo resolved) {
                        for (InetAddress a : resolved.getHostAddresses()) {
                            if (mine.contains(plain(a))) found.complete(resolved.getPort());
                        }
                    }

                    @Override
                    public void onServiceInfoCallbackRegistrationFailed(int error) {}

                    @Override
                    public void onServiceLost() {}

                    @Override
                    public void onServiceInfoCallbackUnregistered() {}
                };
                synchronized (watching) {
                    if (found.isDone()) return;
                    try {
                        nsd.registerServiceInfoCallback(service, DISCOVERY, watch);
                        watching.add(watch);
                    } catch (IllegalArgumentException refused) {
                        Log.w(TAG, "could not look up " + service.getServiceName() + ": " + refused);
                    }
                }
            }

            @Override
            public void onDiscoveryStarted(String serviceType) {}

            @Override
            public void onDiscoveryStopped(String serviceType) {}

            @Override
            public void onServiceLost(NsdServiceInfo service) {}

            @Override
            public void onStartDiscoveryFailed(String serviceType, int error) {
                found.complete(-1);
            }

            @Override
            public void onStopDiscoveryFailed(String serviceType, int error) {}
        };
        nsd.discoverServices(type, NsdManager.PROTOCOL_DNS_SD, listener);
        try {
            return found.get(timeoutMs, TimeUnit.MILLISECONDS);
        } catch (Exception none) {
            return -1;
        } finally {
            try {
                nsd.stopServiceDiscovery(listener);
            } catch (IllegalArgumentException already) {
                // Stopped by its failure.
            }
            synchronized (watching) {
                // Over, also when nothing was found in time.
                found.complete(-1);
                for (NsdManager.ServiceInfoCallback watch : watching) {
                    try {
                        nsd.unregisterServiceInfoCallback(watch);
                    } catch (IllegalArgumentException gone) {
                        // Not registered any more.
                    }
                }
            }
        }
    }

    // --- pairing, once ---

    /**
     * The buddy asked to pair (MainActivity's button): Spatiand's notification to type the code
     * into, then Developer options, at Wireless debugging. Notifications are asked for first.
     */
    static void beginPairing(Activity a) {
        if (a.checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)
                != PackageManager.PERMISSION_GRANTED) {
            a.requestPermissions(new String[] {android.Manifest.permission.POST_NOTIFICATIONS}, NOTIFICATIONS_REQUEST);
            return;
        }
        askForCode(a, null);
        openWirelessDebugging(a);
    }

    /** The answer to the notifications question: on with pairing if allowed. */
    static void notificationsAnswered(Activity a) {
        if (a.checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)
                == PackageManager.PERMISSION_GRANTED) {
            beginPairing(a);
        } else {
            new android.app.AlertDialog.Builder(a)
                    .setTitle("Pairing needs Spatiand's notification")
                    .setMessage("Settings closes the pairing code as soon as it is left, so the code is typed "
                            + "into Spatiand's notification. Allow Spatiand's notifications, then try again.")
                    .setPositiveButton("OK", null)
                    .show();
        }
    }

    /**
     * Developer options, at Wireless debugging. Settings has no page of its own for it that an app
     * may open; ":settings:fragment_args_key" is how Settings' own search finds a row, and
     * where it is not understood the page opens at the top.
     */
    static void openWirelessDebugging(Context c) {
        Intent intent = new Intent(Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        Bundle args = new Bundle();
        args.putString(":settings:fragment_args_key", "toggle_adb_wireless");
        intent.putExtra(":settings:fragment_args_key", "toggle_adb_wireless");
        intent.putExtra(":settings:show_fragment_args", args);
        try {
            c.startActivity(intent);
        } catch (android.content.ActivityNotFoundException none) {
            Log.w(TAG, "no Developer options");
        }
    }

    static NotificationManager notifications(Context c) {
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        nm.createNotificationChannel(new NotificationChannel(CHANNEL, "Spatiand's helper",
                NotificationManager.IMPORTANCE_HIGH));
        return nm;
    }

    static Notification.Builder note(Context c, String title, String text) {
        return new Notification.Builder(c, CHANNEL)
                .setSmallIcon(Icon.createWithResource(c, c.getApplicationInfo().icon))
                .setContentTitle(title)
                .setContentText(text)
                .setStyle(new Notification.BigTextStyle().bigText(text));
    }

    /** The notification the pairing code is typed into; {@code problem} says why it is asked again. */
    static void askForCode(Context c, String problem) {
        RemoteInput input = new RemoteInput.Builder(KEY_CODE).setLabel("Pairing code").build();
        PendingIntent typed = PendingIntent.getBroadcast(c, 0,
                new Intent(ACTION_CODE).setClass(c, Typed.class),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_MUTABLE);
        Notification.Action enter = new Notification.Action.Builder(
                Icon.createWithResource(c, c.getApplicationInfo().icon), "Enter the code", typed)
                .addRemoteInput(input)
                .build();
        String text = (problem != null ? problem + "\n\n" : "")
                + "In Wireless debugging, tap \"Pair device with pairing code\", then type its six digits here.";
        notifications(c).notify(NOTIFICATION, note(c, "Pair Spatiand with Wireless debugging", text)
                .addAction(enter)
                .setOngoing(true)
                .build());
    }

    /** The room has stopped by itself (MainActivity.roomStopped); pressed, it is opened again. */
    static void roomStopped(Context c) {
        String title = "Spatiand has stopped", text = "Open it again to start a new room.";
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        if (!nm.areNotificationsEnabled()) {
            android.widget.Toast.makeText(c.getApplicationContext(), title + ". " + text, android.widget.Toast.LENGTH_LONG).show();
            return;
        }
        nm.createNotificationChannel(new NotificationChannel(ROOM_CHANNEL, "The room",
                NotificationManager.IMPORTANCE_HIGH));
        PendingIntent open = PendingIntent.getActivity(c, 0,
                new Intent(c, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), PendingIntent.FLAG_IMMUTABLE);
        nm.notify(ROOM_NOTIFICATION, note(c, title, text).setChannelId(ROOM_CHANNEL)
                .setContentIntent(open).setAutoCancel(true).build());
    }

    static void tell(Context c, String title, String text, Notification.Action action) {
        Notification.Builder n = note(c, title, text).setAutoCancel(true);
        if (action != null) n.addAction(action);
        notifications(c).notify(NOTIFICATION, n.build());
    }

    /**
     * Spatiand has just been updated: a helper of this APK's started, quietly, as the updated app
     * would at its first need of one. The helper from before the update finds its APK gone and
     * goes, but it can no longer start the updated app itself (its provider, asked during the
     * install, timed out: 2026-12-11), and nothing else started it for minutes. Android starts
     * the app for this broadcast once the update is complete. A helper already attached, or one
     * being started, is left; one left from before, from another APK, is replaced through the
     * lock by the one started here.
     */
    public static final class Updated extends BroadcastReceiver {
        @Override
        public void onReceive(Context context, Intent intent) {
            if (!Intent.ACTION_MY_PACKAGE_REPLACED.equals(intent.getAction())) return;
            Context c = context.getApplicationContext();
            if (!paired(c) || Shell.ready() || starting) return;
            Shell.init(c);
            starting = true;
            PendingResult result = goAsync();
            new Thread(() -> {
                try {
                    Log.i(TAG, "Spatiand updated: starting its helper");
                    startNow(c, true);
                } finally {
                    starting = false;
                    result.finish();
                }
            }, "shell-helper").start();
        }
    }

    /** The code typed into the notification, or its "start by itself" answer. */
    public static final class Typed extends BroadcastReceiver {
        @Override
        public void onReceive(Context context, Intent intent) {
            Context c = context.getApplicationContext();
            if (ACTION_AUTO.equals(intent.getAction())) {
                // Off the main thread: it may start the helper, and the grant is a Binder call
                // that waits for pm.
                PendingResult pending = goAsync();
                new Thread(() -> {
                    try {
                        turnOnByItself(c);
                    } finally {
                        pending.finish();
                    }
                }, "helper-auto").start();
                return;
            }
            Bundle results = RemoteInput.getResultsFromIntent(intent);
            CharSequence code = results == null ? null : results.getCharSequence(KEY_CODE);
            if (code == null) return;
            tell(c, "Pairing Spatiand", "Pairing with Wireless debugging…", null);
            PendingResult pending = goAsync();
            new Thread(() -> {
                try {
                    pair(c, code.toString());
                } finally {
                    pending.finish();
                }
            }, "pairing").start();
        }
    }

    /**
     * The buddy said "Do that by itself": the helper grants WRITE_SECURE_SETTINGS, and only once
     * the app holds it is that remembered and said. The helper may have gone since the
     * notification was posted (the app's process restarted, Wireless debugging dropped): it is
     * started first. Until 2026-12-09 the wish was saved before the grant and the grant's failure
     * not looked at, so a grant that never happened was recorded as done and never offered again.
     */
    static void turnOnByItself(Context c) {
        if (!Shell.ready()) startNow(c, true);
        Shell.grantSecureSettings();
        if (c.checkSelfPermission(android.Manifest.permission.WRITE_SECURE_SETTINGS)
                == PackageManager.PERMISSION_GRANTED) {
            prefs(c).edit().putBoolean("auto", true).apply();
            tell(c, "Spatiand's helper", "After a restart, Spatiand turns Wireless debugging on by itself when it "
                    + "needs its helper, on a Wi-Fi network Wireless debugging has been allowed on.", null);
        } else {
            Log.w(TAG, "WRITE_SECURE_SETTINGS was not granted" + (Shell.ready() ? "" : ": no helper"));
            tell(c, "Spatiand's helper", "Spatiand could not be allowed to turn Wireless debugging on by itself"
                    + (Shell.ready() ? "" : ": its helper is not running. Turn Wireless debugging on and open "
                    + "one of the phone's apps in the room") + ". It is offered again the next time the helper starts.",
                    null);
        }
    }

    static void pair(Context c, String code) {
        String digits = code.replaceAll("[^0-9]", "");
        int port = findPort(c, PAIRING, 6000);
        if (port < 0) {
            askForCode(c, "Spatiand could not find the pairing on this phone. Is \"Pair device with pairing code\" still "
                    + "open in Settings?");
            return;
        }
        String said;
        try {
            said = Native.adbPair("127.0.0.1", port, digits, keyPath(c), NAME);
        } catch (Exception e) {
            said = String.valueOf(e);
        }
        if (!said.isEmpty()) {
            askForCode(c, "That did not pair: " + said);
            return;
        }
        prefs(c).edit().putBoolean("paired", true).apply();
        Log.i(TAG, "paired with Wireless debugging");
        tell(c, "Spatiand is paired", "Starting Spatiand's helper…", null);
        // On a thread of its own: this one is the receiver's (Typed), which Android gives ten
        // seconds and then ends the app for not answering. Pairing is done in those; a helper that
        // does not come is waited for fifteen, and the room and its windows went with the wait.
        start(c, false);
    }

    // --- the glasses, from XREAL's Nebula ---

    /**
     * XREAL's own glasses app. The Beam Pro's framework hands it the glasses at every plug-in, as a
     * fixed handler: Android never asks which app should have them (docs/beam-pro.md). Switching it
     * off is the shell's to do -- what android/setup.sh does from a computer, done here through the
     * phone's own Wireless debugging so that the app alone is enough.
     */
    static final String NEBULA = "com.xreal.evapro.nebula";

    /** Nebula is on this phone and switched on: plugging the glasses in opens it, not Spatiand. */
    static boolean nebulaTakes(Context c) {
        try {
            int state = c.getPackageManager().getApplicationEnabledSetting(NEBULA);
            return state == PackageManager.COMPONENT_ENABLED_STATE_DEFAULT
                    || state == PackageManager.COMPONENT_ENABLED_STATE_ENABLED;
        } catch (IllegalArgumentException none) {
            // No such app: not a Beam Pro, or a build of it without Nebula.
            return false;
        }
    }

    /** MainActivity's button, shown while Nebula takes the glasses: what it does, then doing it. */
    static void askToTakeGlasses(Activity a) {
        if (!paired(a)) {
            new android.app.AlertDialog.Builder(a)
                    .setTitle("Pair Spatiand first")
                    .setMessage("The Beam Pro hands the glasses to XREAL's Nebula whenever they are plugged in. "
                            + "Spatiand switches Nebula off through the phone's Wireless debugging, which it "
                            + "has to be paired with once: tap \"Let Spatiand open the phone's apps in the "
                            + "room\", and when that is done, this again.")
                    .setPositiveButton("OK", null)
                    .show();
            return;
        }
        new android.app.AlertDialog.Builder(a)
                .setTitle("Give the glasses to Spatiand")
                .setMessage("The Beam Pro hands the glasses to XREAL's Nebula whenever they are plugged in, and "
                        + "Android has no question that lets you choose another app for them. Spatiand can "
                        + "switch Nebula off -- it stays installed -- after which plugging the glasses in opens "
                        + "Spatiand.\n\nTo give them back: Android's Settings, Apps, Nebula (among all apps, "
                        + "with system apps shown), Enable.")
                .setPositiveButton("Switch Nebula off", (d, w) -> new Thread(() -> takeGlasses(a), "take-glasses").start())
                .setNegativeButton("Not now", null)
                .show();
    }

    /** Nebula off, and the glasses plugged in made Spatiand's for good; said in a dialog. */
    static void takeGlasses(Activity a) {
        int port = connectPort(a);
        String said;
        if (port < 0) {
            said = "Wireless debugging is off. Turn it on in Developer options, or with its quick settings "
                    + "tile, then tap \"Give the glasses to Spatiand\" again.";
        } else {
            String out;
            try {
                out = Native.adbRun("127.0.0.1", port, keyPath(a), "pm disable-user --user 0 " + NEBULA + " 2>&1");
            } catch (Exception e) {
                out = "error: " + e;
            }
            Log.i(TAG, "nebula: " + out.trim());
            if (nebulaTakes(a)) {
                said = "Nebula could not be switched off: " + out.trim().replaceFirst("^error: ", "")
                        + (out.contains("has the phone paired with Spatiand?")
                                ? "\n\nAndroid has forgotten Spatiand's pairing with Wireless debugging: pair it again."
                                : "");
                if (out.contains("has the phone paired with Spatiand?")) {
                    prefs(a).edit().putBoolean("paired", false).apply();
                }
            } else {
                said = "Nebula is switched off. "
                        + (grantGlasses(a, port)
                                ? "The glasses are Spatiand's now."
                                : "Plug the glasses in, and Spatiand opens; Android asks once whether it may use them.");
            }
        }
        String text = said;
        a.runOnUiThread(() -> {
            if (a.isFinishing() || a.isDestroyed()) return;
            new android.app.AlertDialog.Builder(a)
                    .setTitle("The glasses")
                    .setMessage(text)
                    .setPositiveButton("OK", null)
                    .show();
            if (a instanceof MainActivity) {
                ((MainActivity) a).askForAccess();
                ((MainActivity) a).takeGlasses(false);
            }
        });
    }

    /**
     * A lasting USB permission for the glasses plugged in, as the shell alone may give
     * ({@link Setup}): no question on plugging in from then on, and Spatiand opens by itself.
     * False where there are none plugged in, or it could not be given.
     */
    static boolean grantGlasses(Context c, int port) {
        String command = "CLASSPATH=" + c.getApplicationInfo().sourceDir + " app_process / "
                + Setup.class.getName() + " usb " + c.getApplicationInfo().uid + " 2>&1";
        String out;
        try {
            out = Native.adbRun("127.0.0.1", port, keyPath(c), command);
        } catch (Exception e) {
            out = "error: " + e;
        }
        Log.i(TAG, "glasses' USB: " + out.trim());
        return out.contains("granted ");
    }

    // --- starting the helper ---

    /** A command run as the shell through Wireless debugging; "error: ..." if it could not be. */
    static String run(Context c, int port, String command) {
        try {
            return Native.adbRun("127.0.0.1", port, keyPath(c), command);
        } catch (Exception e) {
            return "error: " + e;
        }
    }

    /** Start the helper if it is not there; {@code quiet}: no notification if it cannot be. */
    static void start(Context c, boolean quiet) {
        Context app = c.getApplicationContext();
        if (Shell.ready() || starting) return;
        starting = true;
        new Thread(() -> {
            try {
                startNow(app, quiet);
            } finally {
                starting = false;
            }
        }, "shell-helper").start();
    }

    /** What could not be done, in the room and, unless quiet, as a notification. */
    static void cannot(Context c, boolean quiet, String text) {
        Log.w(TAG, "shell helper: " + text);
        Native.appsSay("Android apps\n" + text);
        if (!quiet) tell(c, "Spatiand's helper", text, null);
    }

    static boolean mayTurnOn(Context c) {
        return prefs(c).getBoolean("auto", false)
                && c.checkSelfPermission(android.Manifest.permission.WRITE_SECURE_SETTINGS)
                        == PackageManager.PERMISSION_GRANTED;
    }

    /** Wireless debugging's port on this phone, turned on first where Spatiand may; -1 when off. */
    static int connectPort(Context c) {
        int port = findPort(c, CONNECT, 3000);
        if (port < 0 && mayTurnOn(c)) {
            Log.i(TAG, "turning Wireless debugging on");
            Settings.Global.putInt(c.getContentResolver(), "adb_wifi_enabled", 1);
            port = findPort(c, CONNECT, 8000);
        }
        return port;
    }

    static void startNow(Context c, boolean quiet) {
        if (Shell.ready()) return;
        if (!paired(c)) {
            cannot(c, quiet, "Spatiand's helper has to be paired with Wireless debugging once: open Spatiand on "
                    + "the phone and tap \"Let Spatiand open the phone's apps\".");
            return;
        }
        int port = connectPort(c);
        if (port < 0) {
            cannot(c, quiet, "Wireless debugging is off, so Spatiand's helper cannot start. Turn it on in "
                    + "Developer options, or with its quick settings tile.");
            return;
        }
        // Its own session, so it outlives the command that starts it; its log where the shell
        // may write. SIGHUP ignored from the start (trap: inherited by the background child and
        // kept across exec): the command's process group is sent SIGHUP the moment sh has ended
        // (adbd's exec service), and sh ends at once, before its background child has redirected
        // anything or reached setsid. That child was killed then, unseen -- no process, the log not even
        // emptied -- which was "started but has not answered" (11-09, 12-09, 12-10, 12-11): 12 of
        // 15 such starts over exec: died on an idle phone, 0 of 15 with HUP ignored (2026-12-11).
        // Its log is the shell's alone, one made before this too: made as adbd's shell makes a file,
        // everyone may read it, and another app that knows its name may open it there
        // (/data/local/tmp) -- it says which of the phone's apps were opened and when, whose
        // notifications, which Bluetooth devices.
        String command = "trap '' HUP; umask 077; chmod 600 /data/local/tmp/spatiand-shell.log 2>/dev/null; CLASSPATH=" + c.getApplicationInfo().sourceDir
                + " setsid app_process /system/bin --nice-name=spatiand-shell " + ShellHelper.class.getName()
                + " </dev/null >/data/local/tmp/spatiand-shell.log 2>&1 &";
        String out = run(c, port, command);
        if (out.startsWith("error: ") && out.contains("has the phone paired with Spatiand?")) {
            // Once more before the pairing is called forgotten: a handshake that failed once and
            // worked a second later, the key still paired, made the buddy pair again (2026-12-11,
            // the start just after an update: adbd's "Handshake failed ... invalid library").
            Log.i(TAG, "adbd refused the key once (" + out + "); trying again");
            android.os.SystemClock.sleep(1000);
            out = run(c, port, command);
        }
        if (out.startsWith("error: ")) {
            // adbd refused the key (crates/spatiand-adb: the TLS handshake failed): Android forgets
            // a pairing that has not connected for seven days, unless Developer options' "Disable
            // adb authorization timeout" is on. Asked for at once, in the room and as the
            // notification the code is typed into, rather than left for the buddy to find.
            if (out.contains("has the phone paired with Spatiand?")) {
                prefs(c).edit().putBoolean("paired", false).apply();
                String why = "Android has forgotten Spatiand's pairing with Wireless debugging (it does after "
                        + "seven days unless Developer options' \"Disable adb authorization timeout\" is on).";
                Log.i(TAG, "pairing forgotten by adbd: " + out);
                Native.appsSay("Android apps\n" + why + " Pair it again: the code goes into Spatiand's notification.");
                askForCode(c, why);
                return;
            }
            cannot(c, quiet, "Spatiand's helper could not start: " + out.substring(7)
                    + ". If Spatiand is no longer under Wireless debugging's paired devices, pair it again.");
            return;
        }
        // Woken by its attach (Shell.attached), not looked for: an app_process start of the APK
        // just installed can take a few seconds while the phone is busy with the install.
        if (!Shell.awaitReady(15000)) {
            cannot(c, quiet, "Spatiand's helper was started but has not answered.");
            return;
        }
        Log.i(TAG, "shell helper started");
        // Asked for before and not held (an earlier grant failed, or the app was installed
        // again): asked of this helper.
        if (prefs(c).getBoolean("auto", false) && !mayTurnOn(c)) Shell.grantSecureSettings();
        // Glasses plugged into a phone whose Nebula is off, not yet Spatiand's for good.
        if (!nebulaTakes(c)) grantGlasses(c, port);
        // Offered for as long as Spatiand may not do it, whatever was answered before.
        if (!quiet && !mayTurnOn(c)) {
            PendingIntent yes = PendingIntent.getBroadcast(c, 1, new Intent(ACTION_AUTO).setClass(c, Typed.class),
                    PendingIntent.FLAG_IMMUTABLE);
            tell(c, "Android apps are ready in the room",
                    "Android takes Spatiand's helper away at every restart, and whenever Wireless debugging goes off "
                            + "while USB debugging is off. Spatiand can turn Wireless debugging on by itself when it "
                            + "needs the helper again.",
                    new Notification.Action.Builder(Icon.createWithResource(c, c.getApplicationInfo().icon),
                            "Do that by itself", yes).build());
        } else if (!quiet) {
            notifications(c).cancel(NOTIFICATION);
        }
    }
}
