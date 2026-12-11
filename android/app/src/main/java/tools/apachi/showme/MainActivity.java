package tools.apachi.showme;

import android.Manifest;
import android.app.AlertDialog;
import android.app.NativeActivity;
import android.app.PendingIntent;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.provider.OpenableColumns;
import android.content.pm.PackageManager;
import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbManager;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioTrack;
import android.media.MediaScannerConnection;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.system.ErrnoException;
import android.system.Os;
import android.text.InputType;
import android.util.Log;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.EditText;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * The Android shell of Show Me. The app itself is the Rust library named in the manifest;
 * this class gives it what only Java can reach: the app's folders, USB devices and their
 * permission, a text dialog with the system keyboard, the image picker, and the gallery.
 *
 * The Rust side calls the public methods below by name (src/platform.rs, src/capture/android.rs):
 * keep names and signatures in step.
 */
public class MainActivity extends NativeActivity {
    private static final String TAG = "showme";
    private static final String ACTION_USB_PERMISSION = "tools.apachi.showme.USB_PERMISSION";

    private final Map<String, UsbDeviceConnection> connections = new HashMap<>();
    /** Devices whose permission dialog was already shown, so it is not shown again each second. */
    private final Set<String> asked = new HashSet<>();
    private final Map<Integer, String> promptResults = new ConcurrentHashMap<>();
    private static final int REQUEST_IMAGE = 7;
    private final Map<Integer, String> imagePicks = new ConcurrentHashMap<>();
    /** The id of the image pick the system's picker is open for; -1 for none. */
    private volatile int pickingImage = -1;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        // Before the native library loads: it reads these when it starts.
        exportEnvironment();
        super.onCreate(savedInstanceState);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        hideSystemBars();
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] {Manifest.permission.CAMERA}, 1);
        }
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) {
            hideSystemBars();
        }
    }

    private void hideSystemBars() {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController controller = getWindow().getInsetsController();
            if (controller != null) {
                controller.hide(WindowInsets.Type.systemBars());
                controller.setSystemBarsBehavior(
                        WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            }
        } else {
            getWindow().getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                            | View.SYSTEM_UI_FLAG_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                            | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                            | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
    }

    // ---- Environment for the native side ---------------------------------------------------

    private void exportEnvironment() {
        setenv("SHOWME_CONFIG", new File(getFilesDir(), "config.toml").getPath());
        setenv("SHOWME_FFMPEG", new File(getApplicationInfo().nativeLibraryDir, "libffmpeg.so").getPath());
        setenv("SHOWME_RECORD_DIR", recordDir().getPath());
        setenv("TMPDIR", getCacheDir().getPath());
        setenv("HOME", getFilesDir().getPath());
        // The interface is Ukrainian on Ukrainian and Russian phones.
        setenv("SHOWME_LOCALE", Locale.getDefault().toLanguageTag());
        // Test hooks: am start -n tools.apachi.showme/.MainActivity --es SHOWME_TEST_SOURCE pattern
        // Any app can start this activity, so launch parameters may only switch on the test
        // picture and logging: never a folder, the settings file or the program to run.
        Bundle extras = getIntent().getExtras();
        if (extras != null) {
            for (String key : extras.keySet()) {
                Object value = extras.get(key);
                boolean allowed = key.startsWith("SHOWME_TEST_") || key.equals("SHOWME_LOG");
                if (allowed && value != null) {
                    setenv(key, value.toString());
                }
            }
        }
    }

    private static void setenv(String name, String value) {
        try {
            Os.setenv(name, value, true);
        } catch (ErrnoException e) {
            Log.w(TAG, "cannot set " + name, e);
        }
    }

    /**
     * Movies/FPV, where the gallery finds the files. From Android 11 an app may write its own
     * videos there without a permission; older versions get the app's own Movies folder.
     */
    private File recordDir() {
        if (Build.VERSION.SDK_INT >= 30) {
            return new File(
                    Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_MOVIES), "FPV");
        }
        File own = getExternalFilesDir(Environment.DIRECTORY_MOVIES);
        return own != null ? own : new File(getFilesDir(), "Movies");
    }

    // ---- USB video devices -----------------------------------------------------------------

    private static boolean isVideo(UsbDevice device) {
        if (device.getDeviceClass() == UsbConstants.USB_CLASS_VIDEO) {
            return true;
        }
        for (int i = 0; i < device.getInterfaceCount(); i++) {
            if (device.getInterface(i).getInterfaceClass() == UsbConstants.USB_CLASS_VIDEO) {
                return true;
            }
        }
        return false;
    }

    /** One line per connected USB video device: its system name, a tab, the name to show. */
    public synchronized String usbVideoDevices() {
        UsbManager manager = (UsbManager) getSystemService(USB_SERVICE);
        StringBuilder out = new StringBuilder();
        Set<String> present = new HashSet<>();
        if (manager != null) {
            for (UsbDevice device : manager.getDeviceList().values()) {
                if (!isVideo(device)) {
                    continue;
                }
                present.add(device.getDeviceName());
                String label = device.getProductName();
                if (label == null || label.trim().isEmpty()) {
                    label = String.format("USB video %04x:%04x", device.getVendorId(), device.getProductId());
                }
                out.append(device.getDeviceName()).append('\t').append(label.trim()).append('\n');
            }
        }
        // A device that was unplugged may be asked about again when it returns.
        asked.retainAll(present);
        return out.toString();
    }

    /**
     * Opens the device for the native USB code. Returns its file descriptor, -1 while the user
     * has not allowed the device yet (the system's question is shown once), -2 if it is gone or
     * cannot be opened.
     */
    public synchronized int openUsb(String name) {
        UsbManager manager = (UsbManager) getSystemService(USB_SERVICE);
        UsbDevice device = manager == null ? null : manager.getDeviceList().get(name);
        if (device == null) {
            return -2;
        }
        if (!manager.hasPermission(device)) {
            if (asked.add(name)) {
                int flags = Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0;
                Intent answer = new Intent(ACTION_USB_PERMISSION).setPackage(getPackageName());
                manager.requestPermission(device, PendingIntent.getBroadcast(this, 0, answer, flags));
            }
            return -1;
        }
        closeUsb(name);
        UsbDeviceConnection connection = manager.openDevice(device);
        if (connection == null) {
            return -2;
        }
        connections.put(name, connection);
        return connection.getFileDescriptor();
    }

    public synchronized void closeUsb(String name) {
        UsbDeviceConnection connection = connections.remove(name);
        if (connection != null) {
            connection.close();
        }
    }

    // ---- Text entry ------------------------------------------------------------------------

    /** Asks for a line of text with the system keyboard; the answer is fetched by id. */
    public void promptText(final int id, final String title, final String value, final boolean password) {
        runOnUiThread(() -> {
            final EditText input = new EditText(this);
            input.setSingleLine(true);
            input.setInputType(password
                    ? InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD
                    : InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
            // Keep the dialog in view on a sideways phone instead of the keyboard's
            // full-screen editor, and let the keyboard's own "done" key confirm.
            input.setImeOptions(EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
            input.setText(value);
            input.setSelection(input.getText().length());
            AlertDialog dialog = new AlertDialog.Builder(this)
                    .setTitle(title)
                    .setView(input)
                    .setPositiveButton(android.R.string.ok,
                            (d, which) -> promptResults.put(id, "T" + input.getText()))
                    .setNegativeButton(android.R.string.cancel, (d, which) -> promptResults.put(id, "C"))
                    .setOnCancelListener(d -> promptResults.put(id, "C"))
                    .create();
            if (dialog.getWindow() != null) {
                dialog.getWindow().setSoftInputMode(
                        WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
            }
            input.setOnEditorActionListener((view, action, event) -> {
                if (action != EditorInfo.IME_ACTION_DONE) {
                    return false;
                }
                promptResults.put(id, "T" + input.getText());
                dialog.dismiss();
                return true;
            });
            dialog.show();
            input.requestFocus();
        });
    }

    /** "T" + text when confirmed, "C" when dismissed, null while the dialog is open. */
    public String takePromptResult(int id) {
        return promptResults.remove(id);
    }

    // ---- Overlay images --------------------------------------------------------------------

    /** Opens the system's picker for a PNG, JPEG or WebP image; the answer is fetched by id. */
    public void pickImage(final int id) {
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("image/*");
            intent.putExtra(Intent.EXTRA_MIME_TYPES, new String[] {"image/png", "image/jpeg", "image/webp"});
            pickingImage = id;
            try {
                startActivityForResult(intent, REQUEST_IMAGE);
            } catch (RuntimeException e) {
                Log.w(TAG, "no image picker", e);
                pickingImage = -1;
                imagePicks.put(id, "C");
            }
        });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        if (request != REQUEST_IMAGE) {
            super.onActivityResult(request, result, data);
            return;
        }
        final int id = pickingImage;
        pickingImage = -1;
        final Uri uri = (result == RESULT_OK && data != null) ? data.getData() : null;
        if (id < 0) {
            return;
        }
        if (uri == null) {
            imagePicks.put(id, "C");
            return;
        }
        // The copy may take a moment for a large file: not on the UI thread.
        new Thread(() -> {
            try {
                imagePicks.put(id, "T" + copyImage(uri).getPath());
            } catch (IOException | RuntimeException e) {
                Log.w(TAG, "cannot copy the picked image", e);
                imagePicks.put(id, "C");
            }
        }, "image-copy").start();
    }

    /** Copies a picked image into the app's own "overlays" folder, under a name of its own. */
    private File copyImage(Uri uri) throws IOException {
        String name = "image";
        try (Cursor cursor = getContentResolver().query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst() && !cursor.isNull(0)) {
                name = cursor.getString(0);
            }
        }
        name = name.replaceAll("[^A-Za-z0-9._-]", "_");
        File dir = new File(getFilesDir(), "overlays");
        if (!dir.isDirectory() && !dir.mkdirs()) {
            throw new IOException("cannot make " + dir);
        }
        File target = new File(dir, System.currentTimeMillis() + "-" + name);
        try (InputStream in = getContentResolver().openInputStream(uri);
                OutputStream out = new FileOutputStream(target)) {
            if (in == null) {
                throw new IOException("nothing to read");
            }
            byte[] buffer = new byte[64 * 1024];
            int n;
            while ((n = in.read(buffer)) > 0) {
                out.write(buffer, 0, n);
            }
        }
        return target;
    }

    /** "T" + the copied file's path, "C" when nothing was picked, null while the picker is open. */
    public String takeImagePick(int id) {
        return imagePicks.remove(id);
    }

    // ---- Gallery ---------------------------------------------------------------------------

    /** Makes a finished recording visible to the gallery and to a PC over USB. */
    public void scanFile(String path) {
        MediaScannerConnection.scanFile(getApplicationContext(), new String[] {path}, null, null);
    }

    // ---- Detection sound -------------------------------------------------------------------

    /** The two-note chime of the detection sound (same notes as src/chime.rs), off the UI thread. */
    public void playChime(final int volumePercent) {
        new Thread(new Runnable() {
            @Override
            public void run() {
                AudioTrack track = null;
                try {
                    final int rate = 48000;
                    double volume = Math.max(0, Math.min(100, volumePercent)) / 100.0;
                    double amp = volume * 0.8 * 32767.0;
                    int[] freq = {880, 1320};
                    int[] ms = {90, 140};
                    int total = (rate * ms[0] + rate * ms[1]) / 1000;
                    short[] pcm = new short[total];
                    int at = 0;
                    for (int k = 0; k < 2; k++) {
                        int n = rate * ms[k] / 1000;
                        int attack = rate / 200;
                        double tau = n / 3.0;
                        for (int i = 0; i < n; i++) {
                            double env = Math.exp(-i / tau);
                            if (i < attack) env *= (double) i / attack;
                            if (n - i < 48) env *= (n - i) / 48.0;
                            pcm[at++] = (short) Math.round(Math.sin(2 * Math.PI * freq[k] * i / rate) * env * amp);
                        }
                    }
                    track = new AudioTrack.Builder()
                            .setAudioAttributes(new AudioAttributes.Builder()
                                    .setUsage(AudioAttributes.USAGE_ASSISTANCE_SONIFICATION)
                                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                                    .build())
                            .setAudioFormat(new AudioFormat.Builder()
                                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                                    .setSampleRate(rate)
                                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                                    .build())
                            .setBufferSizeInBytes(total * 2)
                            .setTransferMode(AudioTrack.MODE_STATIC)
                            .build();
                    track.write(pcm, 0, total);
                    track.play();
                    Thread.sleep(ms[0] + ms[1] + 100);
                } catch (Exception e) {
                    Log.w("ShowMe", "playChime: " + e);
                } finally {
                    if (track != null) track.release();
                }
            }
        }, "chime").start();
    }
}
