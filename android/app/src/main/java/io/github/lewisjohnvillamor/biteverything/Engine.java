package io.github.lewisjohnvillamor.biteverything;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Environment;
import android.os.Handler;
import android.os.Looper;
import android.os.storage.StorageManager;
import android.os.storage.StorageVolume;
import java.io.File;
import java.util.LinkedHashSet;
import java.util.Set;

/** The Rust engine. Everything but the two callbacks is for the main thread. */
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
        /** What is wrong with the search, or a spelling to try, or null. */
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

    /** Bring the index up to date, now that someone is looking. */
    void start() {
        // A memory card may have come or gone meanwhile.
        configure(at, roots(), hidden());
        start(at);
    }

    /** Write the index and stop working. */
    void pause() {
        pause(at);
    }

    long search(String text, int kind, int sort, int limit) {
        return search(at, text, kind, sort, limit);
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

    // The phone's own storage and any memory card or USB drive.
    private String[] roots() {
        Set<String> all = new LinkedHashSet<>();
        all.add(Environment.getExternalStorageDirectory().getPath());
        if (android.os.Build.VERSION.SDK_INT >= 30) {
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

    private static native long search(long at, String text, int kind, int sort, int limit);

    private static native void opened(long at, String path);

    private static native String row(long page, int row, long[] facts);

    private static native void free(long page);
}
