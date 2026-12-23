package io.github.lewisjohnvillamor.biteverything;

import android.annotation.SuppressLint;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.format.Formatter;
import android.view.View;
import android.widget.PopupMenu;
import android.widget.RadioGroup;
import android.window.OnBackInvokedDispatcher;
import java.io.File;
import java.io.IOException;
import java.text.NumberFormat;
import java.util.ArrayList;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** What takes the space: folder by folder, or the largest files. */
public final class StorageActivity extends Screen {
    private static final int FOLDER = 1;
    // A changing disk is not added up again more often than this.
    private static final int PACE = 1000;

    private final Handler later = new Handler(Looper.getMainLooper());
    private final Runnable load = this::load;
    private RadioGroup which;
    private String at;
    private boolean asked;
    private long asks;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        if (saved != null) {
            at = saved.getString("at");
        }
        which = findViewById(R.id.which);
        which.setVisibility(View.VISIBLE);
        which.check(R.id.by_folder);
        which.setOnCheckedChangeListener((group, id) -> load());
        list.setOnItemLongClickListener((l, v, i, id) -> {
            offer(v, (Row) list.getItemAtPosition(i));
            return true;
        });
        if (Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::back);
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        out.putString("at", at);
    }

    @Override
    @SuppressLint("GestureBackNavigation") // From Android 13 on, a callback is told instead.
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        back();
    }

    @Override
    void back() {
        if (at == null) {
            finish();
            return;
        }
        // Up as far as the storage the folder is on.
        boolean root = List.of(engine.roots()).contains(at);
        String up = new File(at).getParent();
        go(root || engine.roots().length == 1 && List.of(engine.roots()).contains(up) ? null : up);
    }

    private void go(String to) {
        at = to;
        list.setSelection(0);
        load();
    }

    @Override
    void load() {
        later.removeCallbacks(load);
        asked = false;
        if (asking.isShutdown()) {
            return;
        }
        String folder = at;
        boolean largest = which.getCheckedRadioButtonId() == R.id.largest;
        title.setText(folder == null ? getString(R.string.storage) : new File(folder).getName());
        long ask = ++asks;
        asking.execute(() -> {
            JSONObject got = null;
            List<Row> rows = new ArrayList<>();
            try {
                String text = engine.usage(folder);
                if (text != null) {
                    got = new JSONObject(text);
                    long all = Math.max(got.getLong("bytes"), 1);
                    JSONArray from = got.getJSONArray(largest ? "largest" : "items");
                    for (int i = 0; i < from.length(); i++) {
                        JSONArray row = from.getJSONArray(i);
                        long bytes = row.getLong(1);
                        rows.add(new Row(row.getString(0), row.getString(0),
                                new long[] {bytes, 0, row.getLong(2)}, (float) bytes / all));
                    }
                }
            } catch (IOException | JSONException e) {
                got = null;
            }
            JSONObject usage = got;
            runOnUiThread(() -> {
                if (ask == asks) {
                    tell(folder, usage, rows);
                }
            });
        });
    }

    private void tell(String folder, JSONObject usage, List<Row> rows) {
        show(rows);
        if (usage == null) {
            // Not indexed whole yet, or the folder is gone.
            if (folder != null && !new File(folder).isDirectory()) {
                go(null);
                return;
            }
            about.setText(R.string.adding_up);
            return;
        }
        NumberFormat numbers = NumberFormat.getIntegerInstance();
        about.setText(getString(R.string.storage_about,
                Formatter.formatShortFileSize(this, usage.optLong("bytes")),
                numbers.format(usage.optLong("files")), numbers.format(usage.optLong("folders"))));
    }

    @Override
    void tapped(View view, Row row) {
        if (row.facts()[2] == FOLDER) {
            which.check(R.id.by_folder);
            go(row.path());
        } else {
            actions.open(row.path());
        }
    }

    private void offer(View view, Row row) {
        List<String> one = List.of(row.path());
        PopupMenu menu = new PopupMenu(this, view);
        if (row.facts()[2] != FOLDER) {
            menu.getMenu().add(0, 1, 0, R.string.share);
        }
        menu.getMenu().add(0, 2, 1, R.string.rename);
        menu.getMenu().add(0, 3, 2, R.string.move);
        menu.getMenu().add(0, 4, 3, R.string.copy);
        menu.getMenu().add(0, 5, 4, R.string.to_trash);
        // The index hears of the change and has the sizes added up again.
        Runnable then = () -> {};
        menu.setOnMenuItemClickListener(item -> {
            switch (item.getItemId()) {
                case 1 -> actions.share(one);
                case 2 -> actions.rename(row.path(), then);
                case 3 -> actions.place(one, true, then);
                case 4 -> actions.place(one, false, then);
                default -> actions.trash(one, then);
            }
            return true;
        });
        menu.show();
    }

    @Override
    public void onIndex(long count, boolean scanning) {
        if (!asked) {
            asked = true;
            later.postDelayed(load, PACE);
        }
    }

    @Override
    protected void onStop() {
        super.onStop();
        later.removeCallbacksAndMessages(null);
        asked = false;
    }
}
