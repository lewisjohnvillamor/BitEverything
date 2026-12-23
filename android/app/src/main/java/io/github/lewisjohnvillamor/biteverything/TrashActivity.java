package io.github.lewisjohnvillamor.biteverything;

import android.app.AlertDialog;
import android.os.Bundle;
import android.text.format.Formatter;
import android.view.View;
import android.widget.Button;
import android.widget.PopupMenu;
import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONException;

/** What was moved to the trash, to put back or to delete for good. */
public final class TrashActivity extends Screen {
    private Button empty;
    private List<Row> all = List.of();

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        title.setText(R.string.trash);
        empty = findViewById(R.id.action);
        empty.setText(R.string.empty_trash);
        empty.setOnClickListener(v -> forGood(all));
    }

    @Override
    void load() {
        if (asking.isShutdown()) {
            return;
        }
        asking.execute(() -> {
            List<Row> found = new ArrayList<>();
            long size = 0;
            try {
                JSONArray rows = new JSONArray(engine.thrown());
                for (int i = 0; i < rows.length(); i++) {
                    JSONArray row = rows.getJSONArray(i);
                    size += row.getLong(3);
                    found.add(new Row(row.getString(0), row.getString(1),
                            new long[] {row.getLong(3), row.getLong(2), row.getLong(4)}, -1));
                }
            } catch (IOException | JSONException e) {
                // It shows as empty. Nothing in it is touched.
            }
            long taken = size;
            runOnUiThread(() -> {
                all = found;
                show(found);
                empty.setVisibility(found.isEmpty() ? View.GONE : View.VISIBLE);
                about.setText(found.isEmpty() ? getString(R.string.trash_empty)
                        : getString(R.string.trash_about, Formatter.formatShortFileSize(this, taken)));
            });
        });
    }

    @Override
    void tapped(View view, Row row) {
        PopupMenu menu = new PopupMenu(this, view);
        menu.getMenu().add(0, 1, 0, R.string.restore);
        menu.getMenu().add(0, 2, 1, R.string.delete_for_good);
        menu.setOnMenuItemClickListener(item -> {
            if (item.getItemId() == 1) {
                actions.restore(List.of(row.path()), this::load);
            } else {
                forGood(List.of(row));
            }
            return true;
        });
        menu.show();
    }

    private void forGood(List<Row> rows) {
        List<String> paths = new ArrayList<>();
        for (Row row : rows) {
            paths.add(row.path());
        }
        new AlertDialog.Builder(this)
                .setTitle(getResources().getQuantityString(R.plurals.for_good, paths.size(), paths.size()))
                .setMessage(R.string.no_way_back)
                .setPositiveButton(R.string.delete, (d, w) -> actions.delete(paths, this::load))
                .setNegativeButton(R.string.cancel, null)
                .show();
    }

    @Override
    public void onIndex(long count, boolean scanning) {}
}
