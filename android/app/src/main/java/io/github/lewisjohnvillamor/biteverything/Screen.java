package io.github.lewisjohnvillamor.biteverything;

import android.app.Activity;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.widget.BaseAdapter;
import android.widget.ListView;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** A title, a line about it, and a list: the trash and the storage screen. */
abstract class Screen extends Activity implements Engine.Listener {
    /** A row. `share` is the part of a bar to fill, or less than 0 for none. */
    record Row(String path, String shown, long[] facts, float share) {}

    Engine engine;
    Actions actions;
    TextView title;
    TextView about;
    ListView list;
    final ExecutorService asking = Executors.newSingleThreadExecutor();
    private List<Row> rows = new ArrayList<>();
    private boolean started;

    private final BaseAdapter adapter = new BaseAdapter() {
        @Override
        public int getCount() {
            return rows.size();
        }

        @Override
        public Object getItem(int at) {
            return rows.get(at);
        }

        @Override
        public long getItemId(int at) {
            return at;
        }

        @Override
        public View getView(int at, View old, ViewGroup parent) {
            RowView view = old instanceof RowView r ? r : new RowView(Screen.this);
            Row row = rows.get(at);
            view.show(row.shown, row.facts);
            view.fill(row.share);
            return view;
        }
    };

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        setContentView(R.layout.screen);
        engine = ((App) getApplication()).engine();
        actions = new Actions(this, engine);
        title = findViewById(R.id.title);
        about = findViewById(R.id.about);
        list = findViewById(R.id.list);
        list.setAdapter(adapter);
        list.setOnItemClickListener((l, v, at, id) -> tapped(v, rows.get(at)));
        findViewById(R.id.back).setOnClickListener(v -> back());
        keepClear(findViewById(R.id.root));
    }

    @Override
    protected void onStart() {
        super.onStart();
        if (!Engine.allowed(this)) {
            finish();
            return;
        }
        started = true;
        engine.start();
        engine.listen(this);
        load();
    }

    @Override
    protected void onStop() {
        super.onStop();
        if (started) {
            started = false;
            engine.unlisten(this);
            engine.pause();
        }
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
        asking.shutdown();
    }

    /** Show these from now on. */
    void show(List<Row> now) {
        rows = now;
        adapter.notifyDataSetChanged();
    }

    /** Read what to show, and show it. */
    abstract void load();

    abstract void tapped(View view, Row row);

    void back() {
        finish();
    }

    @Override
    public void onPage(Engine.Page page) {}

    // The app draws beneath the system's bars from Android 15 on.
    static void keepClear(View root) {
        root.setOnApplyWindowInsetsListener((v, insets) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets in = insets.getInsets(WindowInsets.Type.systemBars()
                        | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                v.setPadding(in.left, in.top, in.right, in.bottom);
            } else {
                v.setPadding(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(),
                        insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
            }
            return insets;
        });
    }
}
