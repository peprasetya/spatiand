package id.prasetya.spatiand;

import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.net.Uri;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.PersistableBundle;
import android.util.Log;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;

/**
 * The phone's clipboard, joined to the room's (crates/spatiand-android/src/android/clipboard.rs):
 * copy in one of the phone's apps and paste in SpatiMesh, a host's window or one of Spatiand's
 * apps, and the other way round -- as the Mac's pasteboard is joined (mac/.../Clipboard.swift).
 *
 * <p>This end only reads and writes Android's clipboard; what to offer and what to put is the
 * room's. When the clipboard may have changed it looks (its description's timestamp), and if it
 * has, says what it holds: text, or a picture as PNG. It is told so by Android while Spatiand has
 * the focus (a clip-changed listener), by the activity when it gains the focus (a copy made in
 * another app meanwhile), and by the shell helper while it has not (the helper's own listener,
 * {@code ShellHelper.TOLD_CLIP}). Until 2026-12-09 it looked every 0.4 s, as the Mac's does.
 *
 * <p>A clip marked sensitive -- a password copied in a password manager -- is said to be there and
 * not read ({@code Native.clipboardSecret}); its text is read when something in the room or on a
 * host pastes it ({@link #readSecret}), if it is there still. The owner, 2026-12-28: "announce such
 * copy"; until then it was kept from the room.
 *
 * <p>Android lets an app read the clipboard only while it has the focus (Android 10 and later).
 * Spatiand has it while its touch area is on the phone's screen, which is while the room is in
 * use; when it has not, Spatiand's shell helper reads it -- the shell may read it in the
 * background -- text only, since a picture's address is granted to whoever reads the clipboard,
 * which would then be the shell. Writing is any app's to do.
 */
final class PhoneClipboard {
    static final String TAG = "spatiand";
    /** The largest picture taken from the clipboard: the room's eager limit (local_board.rs). */
    static final int LARGEST_PICTURE = 8 << 20;

    private static PhoneClipboard running;

    private final Context context;
    private final ClipboardManager board;
    private final Handler handler;
    /** The timestamp of the clip last read or written, so each is said once. */
    private long seen = -1;
    /** The timestamp of the sensitive clip last said to be there, for the paste that asks for it. */
    private long secret = -1;
    private int written;

    static synchronized void start(Context c) {
        if (running == null) running = new PhoneClipboard(c.getApplicationContext());
    }

    private PhoneClipboard(Context context) {
        this.context = context;
        board = context.getSystemService(ClipboardManager.class);
        HandlerThread thread = new HandlerThread("clipboard");
        thread.start();
        handler = new Handler(thread.getLooper());
        handler.post(this::look);
        // Android calls this only while Spatiand may read the clipboard: while it has the focus.
        board.addPrimaryClipChangedListener(PhoneClipboard::changed);
    }

    /** The clipboard may have changed: looked at on the clipboard's thread. From any thread. */
    static void changed() {
        PhoneClipboard c = running;
        if (c != null) c.handler.post(c::look);
    }

    /** Whether this app may read the clipboard itself now: its activity has the focus. */
    private static boolean mayRead() {
        MainActivity main = MainActivity.running;
        return main != null && main.hasWindowFocus();
    }

    private void look() {
        try {
            long stamp = stamp();
            if (stamp > 0 && stamp != seen) {
                seen = stamp;
                read();
            }
        } catch (Exception e) {
            Log.w(TAG, "clipboard: " + e);
        }
    }

    /** When the clip on the clipboard was put there; 0 for none, -1 when that cannot be found out. */
    private long stamp() {
        if (mayRead()) {
            ClipDescription d = board.getPrimaryClipDescription();
            return d == null ? 0 : d.getTimestamp();
        }
        if (Shell.ready()) return Shell.clipStamp();
        return -1;
    }

    private void read() {
        if (!mayRead()) {
            if (Shell.clipSecret()) {
                secret = seen;
                Native.clipboardSecret();
                return;
            }
            String text = Shell.clipText();
            if (text != null && !text.isEmpty()) Native.clipboardText(text);
            return;
        }
        ClipDescription about = board.getPrimaryClipDescription();
        if (sensitive(about)) {
            if (othersSecret(about)) {
                secret = seen;
                Native.clipboardSecret();
            }
            return;
        }
        ClipData clip = board.getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) return;
        // (Put there since its description was read: looked at again when Android tells of it.)
        if (sensitive(clip.getDescription())) return;
        ClipData.Item item = clip.getItemAt(0);
        Uri uri = item.getUri();
        String type = uri == null ? null : context.getContentResolver().getType(uri);
        if (uri != null && type != null && type.startsWith("image/")) {
            byte[] png = picture(uri, type);
            if (png != null) {
                Native.clipboardImage(png);
                return;
            }
        }
        CharSequence text = item.getText();
        if (text == null && uri == null) text = item.coerceToText(context);
        if (text != null && text.length() > 0) Native.clipboardText(text.toString());
    }

    /**
     * Something pastes the sensitive text said to be on the clipboard: read now, and said to the
     * room. Always answered, with nothing if another clip has taken its place, it was cleared or it
     * may not be read, so that the paste ends.
     */
    static void readSecret() {
        PhoneClipboard c = running;
        if (c != null) c.handler.post(() -> Native.clipboardSecretText(c.secretText()));
    }

    private String secretText() {
        try {
            if (secret <= 0 || stamp() != secret) return "";
            if (!mayRead()) {
                String text = Shell.clipSecretText();
                return text == null ? "" : text;
            }
            ClipData clip = board.getPrimaryClip();
            if (clip == null || clip.getItemCount() == 0 || !sensitive(clip.getDescription())) return "";
            CharSequence text = clip.getItemAt(0).coerceToText(context);
            return text == null ? "" : text.toString();
        } catch (Exception e) {
            Log.w(TAG, "clipboard: the sensitive text could not be read: " + e.getClass().getSimpleName());
            return "";
        }
    }

    /** A copied picture as PNG: as it is if it is one, drawn again as one if not. */
    private byte[] picture(Uri uri, String type) {
        try (InputStream in = context.getContentResolver().openInputStream(uri)) {
            if (in == null) return null;
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[65536];
            for (int n; (n = in.read(buffer)) > 0; ) {
                bytes.write(buffer, 0, n);
                if (bytes.size() > LARGEST_PICTURE * 4) return null;
            }
            byte[] read = bytes.toByteArray();
            if (type.equals("image/png") && read.length <= LARGEST_PICTURE) return read;
            Bitmap bitmap = BitmapFactory.decodeByteArray(read, 0, read.length);
            if (bitmap == null) return null;
            ByteArrayOutputStream png = new ByteArrayOutputStream();
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, png);
            bitmap.recycle();
            return png.size() <= LARGEST_PICTURE ? png.toByteArray() : null;
        } catch (Exception e) {
            Log.w(TAG, "clipboard: the copied picture could not be read: " + e);
            return null;
        }
    }

    // --- what the room copied, put on the phone's clipboard ---

    /**
     * Text copied in the room; `secret` when the room's copy said it is one (a password manager's):
     * marked sensitive, so Android does not show it in its clipboard preview.
     */
    static void putText(String text, boolean secret) {
        PhoneClipboard c = running;
        if (c == null) return;
        c.handler.post(() -> {
            ClipData clip = ClipData.newPlainText(OURS, text);
            if (secret) {
                PersistableBundle extras = new PersistableBundle();
                extras.putBoolean(IS_SENSITIVE, true);
                clip.getDescription().setExtras(extras);
            }
            c.put(clip);
        });
    }

    /** ClipDescription.EXTRA_IS_SENSITIVE (Android 13), read and written by any version. */
    static final String IS_SENSITIVE = "android.content.extra.IS_SENSITIVE";

    /** What a clip the room put there is called. */
    private static final String OURS = "Spatiand";

    /** Whether the clip's owner marked it sensitive (a password): its text is read for a paste only. */
    static boolean sensitive(ClipDescription d) {
        PersistableBundle extras = d == null ? null : d.getExtras();
        return extras != null && extras.getBoolean(IS_SENSITIVE, false);
    }

    /** Whether it is text marked so by another app, not a secret of the room's own put there. */
    static boolean othersSecret(ClipDescription d) {
        return sensitive(d) && d.hasMimeType("text/*") && !OURS.contentEquals(d.getLabel() == null ? "" : d.getLabel());
    }

    /**
     * A picture copied in the room: a file of the app's own, handed out by its read-only provider
     * (OpenFiles), whose address Android grants to whichever app pastes it.
     */
    static void putImage(byte[] png) {
        PhoneClipboard c = running;
        if (c == null) return;
        c.handler.post(() -> {
            File dir = new File(c.context.getCacheDir(), "clipboard");
            dir.mkdirs();
            File[] old = dir.listFiles();
            if (old != null) for (File f : old) f.delete();
            File file = new File(dir, "copied-" + (++c.written) + ".png");
            try (FileOutputStream out = new FileOutputStream(file)) {
                out.write(png);
            } catch (Exception e) {
                Log.w(TAG, "clipboard: could not keep the copied picture: " + e);
                return;
            }
            c.put(ClipData.newUri(c.context.getContentResolver(), OURS, OpenFiles.uriFor(file.getPath())));
        });
    }

    private void put(ClipData clip) {
        try {
            board.setPrimaryClip(clip);
            // Said already: the room knows what it put there.
            if (mayRead()) {
                ClipDescription d = board.getPrimaryClipDescription();
                if (d != null) seen = d.getTimestamp();
            } else if (Shell.ready()) {
                seen = Shell.clipStamp();
            }
        } catch (Exception e) {
            Log.w(TAG, "clipboard: could not put the room's copy on the phone's: " + e);
        }
    }
}
