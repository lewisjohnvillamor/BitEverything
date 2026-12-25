package io.github.lewisjohnvillamor.biteverything;

import android.Manifest;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Environment;
import android.os.Handler;
import android.os.Looper;
import android.os.storage.StorageManager;
import android.os.storage.StorageVolume;
import java.io.File;
import java.io.IOException;
import java.util.LinkedHashSet;
import java.util.Set;

/**
 * The Rust engine. For the main thread, but for its two callbacks and what
 * PictureReader calls.
 */
final class Engine {
    static {
        System.loadLibrary("bite");
    }

    interface Listener {
        /** New results. The page before this one is closed right after. */
        void onPage(Page page);

        void onIndex(long count, boolean scanning);
    }

    /** One search's results, which stay in the engine until read. */
    static final class Page {
        /** Which search found it, in the order they were asked. */
        final long id;
        final long total;
        final int rows;
        final long micros;
        /** Nothing has that name. These are close to it. */
        final boolean loose;
        /** Files are still being read. */
        final boolean partial;
        /** What is wrong with the search, or what was searched for without its typing mistakes, or null. */
        final String note;
        final boolean wrong;
        private long at;

        Page(long id, long at, long total, int rows, long micros, int state, boolean wrong, String note) {
            this.id = id;
            this.at = at;
            this.total = total;
            this.rows = rows;
            this.micros = micros;
            this.loose = (state & 1) != 0;
            this.partial = (state & 2) != 0;
            this.wrong = wrong;
            this.note = note;
        }

        /** The path at `row`, with its size, time and kind put in `facts`. */
        String row(int row, long[] facts) {
            return at == 0 ? null : Engine.row(at, row, facts);
        }

        private void close() {
            if (at != 0) {
                free(at);
                at = 0;
            }
        }
    }

    private final Context context;
    private final SharedPreferences kept;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final long at;
    private Listener listener;
    private Page page;
    // The screen and the picture job each need the engine for a while.
    private int users;

    // Between the engine's threads and the main one. Only the latest page
    // waits, so results never queue up behind a busy screen.
    private final Object lock = new Object();
    private Page next;
    private long count;
    private boolean scanning = true;
    private boolean told;

    Engine(Context context) {
        this.context = context;
        kept = context.getSharedPreferences("settings", Context.MODE_PRIVATE);
        at = open(context.getNoBackupFilesDir().getPath(), roots(), hidden());
    }

    void listen(Listener to) {
        listener = to;
        if (to != null) {
            if (page != null) {
                to.onPage(page);
            }
            deliver();
        }
    }

    /** The next screen may be listening already. */
    void unlisten(Listener from) {
        if (listener == from) {
            listener = null;
        }
    }

    /** Bring the index up to date, now that someone is looking. */
    void start() {
        // A memory card may have come or gone meanwhile.
        users++;
        configure(at, roots(), hidden());
        start(at);
    }

    /** Write the index and stop working, unless someone else still needs it. */
    void pause() {
        users--;
        if (users == 0) {
            pause(at);
        }
    }

    long search(String text, int kind, int sort, int limit, boolean inside) {
        return search(at, text, kind, sort, limit, inside);
    }

    /** Remember that a file was opened, so that it comes first next time. */
    void opened(String path) {
        opened(at, path);
    }

    boolean hidden() {
        return kept.getBoolean("hidden", false);
    }

    void setHidden(boolean hidden) {
        kept.edit().putBoolean("hidden", hidden).apply();
        configure(at, roots(), hidden);
    }

    /** Whether the person asked for text in pictures to be read. */
    boolean readsPictures() {
        return kept.getBoolean("pictures", false);
    }

    void setReadsPictures(boolean reads) {
        kept.edit().putBoolean("pictures", reads).apply();
        if (!reads) {
            forgetPictures(at);
        }
    }

    private static boolean prepared;

    /** Load the text recognition library, once in the app's life. */
    void prepareReading() {
        synchronized (Engine.class) {
            if (!prepared) {
                com.google.mlkit.common.MlKit.initialize(context);
                prepared = true;
            }
        }
    }

    /**
     * The next picture to read, null when none is left, empty to wait. It
     * is the number of the page of a PDF, or 0, a space, and the path.
     */
    String nextPicture() {
        return nextPicture(at);
    }

    /** The text in it. Of a page, also how many its PDF has, or 0. */
    void pictured(String text, int pages) {
        pictured(at, text, pages);
    }

    /** The picture under way is left for another time. */
    void leavePicture() {
        leavePicture(at);
    }

    /**
     * How many pictures are read, in the upper half, of how many. Not
     * for the main thread: it may list every picture.
     */
    long progress() {
        return progress(at);
    }

    /** The same of PDF, Word and other documents. */
    long documents() {
        return documents(at);
    }

    // What follows is not for the main thread. Each says in an exception, in
    // words for the person, why it was not done.

    /** Give a file another name, and return its path then. */
    String rename(String path, String name) throws IOException {
        return rename(at, path, name);
    }

    /** Move to the trash, and return where in there. */
    String trash(String path) throws IOException {
        return trash(at, path);
    }

    /** Put back something `trash` returned, and return where that is. */
    String restore(String path) throws IOException {
        return restore(at, path);
    }

    /** Delete something in the trash for good. */
    void delete(String path) throws IOException {
        delete(at, path);
    }

    /** Copy or move into a folder, and return where it is there. */
    String place(String path, String folder, boolean cut) throws IOException {
        return place(at, path, folder, cut);
    }

    /** What is in the trash, as JSON. See core/src/bridge.rs. */
    String thrown() throws IOException {
        return thrown(at);
    }

    /** What takes the space in a folder, or in all, as JSON, or null. */
    String usage(String folder) throws IOException {
        return usage(at, folder);
    }

    /** Write every result of the latest search to a file. */
    long export(String file, boolean loose) throws IOException {
        return export(at, file, loose);
    }

    /** Where something was last moved or copied to, or null. */
    String lastFolder() {
        return kept.getString("folder", null);
    }

    void setLastFolder(String path) {
        kept.edit().putString("folder", path).apply();
    }

    static boolean allowed(Context context) {
        return Build.VERSION.SDK_INT >= 30 ? Environment.isExternalStorageManager()
                : context.checkSelfPermission(Manifest.permission.READ_EXTERNAL_STORAGE)
                        == PackageManager.PERMISSION_GRANTED;
    }

    // The phone's own storage and any memory card or USB drive.
    String[] roots() {
        Set<String> all = new LinkedHashSet<>();
        all.add(Environment.getExternalStorageDirectory().getPath());
        if (Build.VERSION.SDK_INT >= 30) {
            for (StorageVolume v : context.getSystemService(StorageManager.class).getStorageVolumes()) {
                File folder = v.getDirectory();
                if (folder != null) {
                    all.add(folder.getPath());
                }
            }
        } else {
            for (File own : context.getExternalFilesDirs(null)) {
                // .../Android/data/<app>/files on each volume.
                int end = own == null ? -1 : own.getPath().indexOf("/Android/data/");
                if (end > 0) {
                    all.add(own.getPath().substring(0, end));
                }
            }
        }
        return all.toArray(new String[0]);
    }

    // Called by name from the engine's threads. See core/src/bridge.rs.
    @SuppressWarnings("unused")
    private void found(long id, long at, long total, int rows, long micros, int state, boolean wrong, String note) {
        Page page = new Page(id, at, total, rows, micros, state, wrong, note);
        synchronized (lock) {
            if (next != null) {
                next.close();
            }
            next = page;
            tell();
        }
    }

    @SuppressWarnings("unused")
    private void indexed(long count, boolean scanning) {
        synchronized (lock) {
            this.count = count;
            this.scanning = scanning;
            tell();
        }
    }

    private void tell() {
        if (!told) {
            told = true;
            main.postAtFrontOfQueue(this::deliver);
        }
    }

    private void deliver() {
        Page now;
        long count;
        boolean scanning;
        synchronized (lock) {
            told = false;
            now = next;
            next = null;
            count = this.count;
            scanning = this.scanning;
        }
        if (now != null) {
            Page before = page;
            page = now;
            if (listener != null) {
                listener.onPage(now);
            }
            if (before != null) {
                before.close();
            }
        }
        if (listener != null) {
            listener.onIndex(count, scanning);
        }
    }

    private native long open(String folder, String[] roots, boolean hidden);

    private static native void start(long at);

    private static native void pause(long at);

    private static native void configure(long at, String[] roots, boolean hidden);

    private static native long search(long at, String text, int kind, int sort, int limit, boolean inside);

    private static native void opened(long at, String path);

    private static native String nextPicture(long at);

    private static native void pictured(long at, String text, int pages);

    private static native void leavePicture(long at);

    private static native long progress(long at);

    private static native long documents(long at);

    private static native String rename(long at, String path, String name) throws IOException;

    private static native String trash(long at, String path) throws IOException;

    private static native String restore(long at, String path) throws IOException;

    private static native void delete(long at, String path) throws IOException;

    /** End the copy under way and those after it, or let them run again. */
    static native void stop(boolean stop);

    private static native String place(long at, String path, String folder, boolean cut) throws IOException;

    private static native String thrown(long at) throws IOException;

    private static native String usage(long at, String folder) throws IOException;

    private static native long export(long at, String file, boolean loose) throws IOException;

    private static native void forgetPictures(long at);

    private static native String row(long page, int row, long[] facts);

    private static native void free(long page);
}
