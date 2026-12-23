package io.github.lewisjohnvillamor.biteverything;

import android.app.Activity;
import android.content.ContentResolver;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.Environment;
import android.provider.MediaStore;
import android.util.Log;
import java.io.File;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.LinkedBlockingQueue;

/**
 * Times the engine beside the two ways an app can search files with what
 * Android itself offers: asking the system's media database, and walking the
 * folders. Same phone, same files, same queries. Debug builds only:
 *
 *   adb shell am start -n <package>/.BenchActivity -e queries "invoice,img_00"
 *   adb logcat -s BiteBench
 */
public final class BenchActivity extends Activity implements Engine.Listener {
    private static final String TAG = "BiteBench";
    private static final int ROUNDS = 7;
    private static final int PAGE = 2000;

    private final LinkedBlockingQueue<Engine.Page> pages = new LinkedBlockingQueue<>();
    private volatile long wanted = -1;
    private volatile long began;
    private volatile long settled;
    private volatile long count;
    private Engine engine;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        String queries = getIntent().getStringExtra("queries");
        String[] all = (queries == null ? "invoice,img_00,a,zzzz" : queries).split(",");
        engine = ((App) getApplication()).engine();
        engine.listen(this);
        began = System.nanoTime();
        engine.start();
        new Thread(() -> run(all)).start();
    }

    @Override
    public void onPage(Engine.Page page) {
        if (page.id == wanted && !page.partial) {
            wanted = -1;
            pages.offer(page);
        }
    }

    @Override
    public void onIndex(long count, boolean scanning) {
        this.count = count;
        if (!scanning && settled == 0) {
            settled = System.nanoTime();
        }
    }

    private interface Search {
        long run(String text) throws Exception;
    }

    private void run(String[] queries) {
        try {
            while (settled == 0) {
                Thread.sleep(5);
            }
            Log.i(TAG, String.format(Locale.ROOT, "index complete after %.0f ms, %d entries",
                    (settled - began) / 1e6, count));
            for (String text : queries) {
                time("engine", text, ROUNDS, this::engine);
                time("mediastore", text, ROUNDS, this::mediaStore);
                time("walk", text, 1, this::walk);
            }
            Log.i(TAG, "done");
        } catch (Exception e) {
            Log.e(TAG, "failed", e);
        }
    }

    private void time(String how, String text, int rounds, Search search) throws Exception {
        double[] took = new double[rounds];
        long found = 0;
        for (int i = 0; i < rounds; i++) {
            long from = System.nanoTime();
            found = search.run(text);
            took[i] = (System.nanoTime() - from) / 1e6;
        }
        Arrays.sort(took);
        Log.i(TAG, String.format(Locale.ROOT, "%-10s %-10s median %9.1f ms, best %9.1f ms, %d found",
                how, text, took[rounds / 2], took[0], found));
    }

    // From the call to the page being handed over on the main thread.
    private long engine(String text) throws Exception {
        // Something else first, so that the answer is never the last one again.
        ask("qqqq");
        return ask(text).total;
    }

    private Engine.Page ask(String text) throws Exception {
        runOnUiThread(() -> wanted = engine.search(text, 0, 0, PAGE, false));
        return pages.take();
    }

    // What the system's own file picker and gallery apps search.
    private long mediaStore(String text) {
        Uri files = MediaStore.Files.getContentUri("external");
        String[] columns = {
            MediaStore.Files.FileColumns.DATA, MediaStore.Files.FileColumns.SIZE,
            MediaStore.Files.FileColumns.DATE_MODIFIED,
        };
        Bundle how = new Bundle();
        how.putString(ContentResolver.QUERY_ARG_SQL_SELECTION, "_display_name LIKE ?");
        how.putStringArray(ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, new String[] {"%" + text + "%"});
        how.putString(ContentResolver.QUERY_ARG_SQL_SORT_ORDER, "date_modified DESC");
        try (Cursor c = getContentResolver().query(files, columns, how, null)) {
            // Only the page a list would show is read, as with the engine.
            for (int i = 0; i < PAGE && c.moveToNext(); i++) {
                c.getString(0);
                c.getLong(1);
                c.getLong(2);
            }
            return c.getCount();
        }
    }

    // What an app without an index has to do for every search.
    private long walk(String text) {
        List<String> found = new ArrayList<>();
        ArrayDeque<File> folders = new ArrayDeque<>();
        folders.add(Environment.getExternalStorageDirectory());
        while (!folders.isEmpty()) {
            File[] inside = folders.remove().listFiles();
            if (inside == null) {
                continue;
            }
            for (File file : inside) {
                if (file.isHidden()) {
                    continue;
                }
                if (file.getName().toLowerCase(Locale.ROOT).contains(text)) {
                    found.add(file.getPath());
                }
                if (file.isDirectory()) {
                    folders.add(file);
                }
            }
        }
        return found.size();
    }
}
