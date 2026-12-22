package io.github.lewisjohnvillamor.biteverything;

import android.Manifest;
import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.provider.Settings;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.KeyEvent;
import android.view.Menu;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.AbsListView;
import android.widget.BaseAdapter;
import android.widget.EditText;
import android.widget.ListView;
import android.widget.PopupMenu;
import android.widget.RadioGroup;
import android.widget.TextView;
import android.widget.Toast;
import java.io.File;
import java.text.NumberFormat;

public final class MainActivity extends Activity implements Engine.Listener {
    /** How many rows the first page holds. Scrolling to its end asks for more. */
    private static final int FIRST = 2000;
    private static final int FOLDER = 1;
    // In the order `search` in core/src/bridge.rs numbers them.
    private static final int[] KINDS = {
        R.id.all, R.id.folders, R.id.documents, R.id.images, R.id.videos, R.id.audio, R.id.archives,
    };
    private static final int[] SORTS = {
        R.string.sort_best, R.string.sort_name, R.string.sort_newest, R.string.sort_largest,
    };

    private Engine engine;
    private EditText query;
    private View clear;
    private View grant;
    private TextView status;
    private TextView empty;
    private ListView list;
    private final Rows rows = new Rows();
    private final NumberFormat numbers = NumberFormat.getIntegerInstance();

    private int kind;
    private int sort;
    private int limit = FIRST;
    // The first search whose answer belongs at the top of the list.
    private long fresh;
    private Engine.Page page;
    private long count;
    private boolean scanning = true;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        setContentView(R.layout.main);
        engine = ((App) getApplication()).engine();
        query = findViewById(R.id.query);
        clear = findViewById(R.id.clear);
        grant = findViewById(R.id.grant);
        status = findViewById(R.id.status);
        empty = findViewById(R.id.empty);
        list = findViewById(R.id.list);
        if (saved != null) {
            kind = saved.getInt("kind");
            sort = saved.getInt("sort");
        }
        keepClear(findViewById(R.id.root));

        list.setAdapter(rows);
        list.setOnItemClickListener((l, v, at, id) -> open(rows.path(at), rows.facts[2]));
        list.setOnItemLongClickListener((l, v, at, id) -> {
            offer(v, rows.path(at), rows.facts[2]);
            return true;
        });
        list.setOnScrollListener(new AbsListView.OnScrollListener() {
            @Override
            public void onScrollStateChanged(AbsListView view, int state) {
                if (state == SCROLL_STATE_TOUCH_SCROLL) {
                    hideKeyboard();
                }
            }

            @Override
            public void onScroll(AbsListView view, int first, int seen, int all) {
                // A page that is full, of more than it holds, with its end in sight.
                if (page != null && page.rows >= limit && page.total > limit && first + seen > all - 200) {
                    limit = (int) Math.min(limit * 4L, Integer.MAX_VALUE);
                    ask();
                }
            }
        });
        query.addTextChangedListener(new TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {}

            @Override
            public void onTextChanged(CharSequence s, int start, int before, int count) {
                clear.setVisibility(s.length() == 0 ? View.INVISIBLE : View.VISIBLE);
                search();
            }

            @Override
            public void afterTextChanged(Editable s) {}
        });
        query.setOnEditorActionListener((v, action, event) -> {
            boolean done = action == EditorInfo.IME_ACTION_SEARCH
                    || event != null && event.getKeyCode() == KeyEvent.KEYCODE_ENTER;
            if (done) {
                hideKeyboard();
            }
            return done;
        });
        clear.setOnClickListener(v -> query.setText(""));
        findViewById(R.id.more).setOnClickListener(this::options);
        findViewById(R.id.allow).setOnClickListener(v -> askForAccess());
        empty.setOnClickListener(v -> {
            if (page != null && page.note != null && !page.wrong) {
                query.setText(page.note);
                query.setSelection(query.length());
            }
        });
        RadioGroup chips = findViewById(R.id.kinds);
        chips.check(KINDS[kind]);
        chips.setOnCheckedChangeListener((group, id) -> {
            for (int i = 0; i < KINDS.length; i++) {
                if (KINDS[i] == id) {
                    kind = i;
                }
            }
            search();
        });
        query.requestFocus();
    }

    @Override
    protected void onStart() {
        super.onStart();
        boolean allowed = allowed();
        grant.setVisibility(allowed ? View.GONE : View.VISIBLE);
        list.setVisibility(allowed ? View.VISIBLE : View.GONE);
        status.setVisibility(allowed ? View.VISIBLE : View.GONE);
        engine.listen(this);
        if (allowed) {
            engine.start();
            search();
        }
        tell();
    }

    @Override
    protected void onStop() {
        super.onStop();
        engine.pause();
        engine.listen(null);
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        out.putInt("kind", kind);
        out.putInt("sort", sort);
    }

    // The app draws beneath the system's bars from Android 15 on.
    private static void keepClear(View root) {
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

    private void search() {
        limit = FIRST;
        fresh = ask();
    }

    private long ask() {
        return allowed() ? engine.search(query.getText().toString(), kind, sort, limit) : 0;
    }

    @Override
    public void onPage(Engine.Page now) {
        boolean top = fresh != 0 && now.id >= fresh;
        page = now;
        rows.notifyDataSetChanged();
        if (top) {
            fresh = 0;
            list.setSelection(0);
        }
        tell();
    }

    @Override
    public void onIndex(long count, boolean scanning) {
        this.count = count;
        this.scanning = scanning;
        tell();
    }

    // The line beneath the search box, and what stands in for no results.
    private void tell() {
        if (!allowed()) {
            empty.setVisibility(View.GONE);
            return;
        }
        String all = numbers.format(count);
        boolean none = page == null || page.total == 0;
        if (scanning) {
            status.setText(getString(R.string.indexing, all));
        } else if (page == null || query.length() == 0 && kind == 0) {
            status.setText(getString(R.string.indexed, all));
        } else if (page.loose) {
            status.setText(getString(R.string.close, numbers.format(page.total)));
        } else {
            NumberFormat time = NumberFormat.getInstance();
            time.setMaximumFractionDigits(page.micros < 10_000 ? 1 : 0);
            status.setText(getString(page.partial ? R.string.reading : R.string.found,
                    numbers.format(page.total), all, time.format(page.micros / 1000.)));
        }
        empty.setVisibility(none && !scanning && page != null ? View.VISIBLE : View.GONE);
        if (none && page != null) {
            empty.setText(page.wrong ? page.note
                    : page.note != null ? getString(R.string.did_you_mean, page.note)
                    : getString(R.string.nothing));
        }
    }

    private boolean allowed() {
        return Build.VERSION.SDK_INT >= 30 ? Environment.isExternalStorageManager()
                : checkSelfPermission(Manifest.permission.READ_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED;
    }

    private void askForAccess() {
        if (Build.VERSION.SDK_INT < 30) {
            requestPermissions(new String[] {Manifest.permission.READ_EXTERNAL_STORAGE}, 1);
            return;
        }
        try {
            startActivity(new Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                    Uri.fromParts("package", getPackageName(), null)));
        } catch (ActivityNotFoundException e) {
            // Some phones have only the list of all apps.
            startActivity(new Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION));
        }
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] names, int[] results) {
        // The question does not stop the activity, so nothing else starts it.
        onStart();
    }

    private void options(View from) {
        PopupMenu menu = new PopupMenu(this, from);
        for (int i = 0; i < SORTS.length; i++) {
            menu.getMenu().add(1, i, Menu.NONE, SORTS[i]).setChecked(i == sort);
        }
        menu.getMenu().setGroupCheckable(1, true, true);
        menu.getMenu().add(2, 100, Menu.NONE, R.string.hidden).setCheckable(true).setChecked(engine.hidden());
        menu.setOnMenuItemClickListener(item -> {
            if (item.getItemId() == 100) {
                engine.setHidden(!engine.hidden());
            } else {
                sort = item.getItemId();
                search();
            }
            return true;
        });
        menu.show();
    }

    private void offer(View row, String path, long kind) {
        if (path == null) {
            return;
        }
        PopupMenu menu = new PopupMenu(this, row);
        Menu items = menu.getMenu();
        items.add(0, 1, 0, kind == FOLDER ? R.string.look_inside : R.string.open);
        if (kind != FOLDER) {
            items.add(0, 2, 1, R.string.share);
        }
        items.add(0, 3, 2, R.string.show_folder);
        items.add(0, 4, 3, R.string.copy_path);
        menu.setOnMenuItemClickListener(item -> {
            switch (item.getItemId()) {
                case 1 -> open(path, kind);
                case 2 -> send(new Intent(Intent.ACTION_SEND)
                        .setType(Files.type(path))
                        .putExtra(Intent.EXTRA_STREAM, Files.address(this, path)), path);
                case 3 -> lookIn(new File(path).getParent());
                default -> getSystemService(ClipboardManager.class)
                        .setPrimaryClip(ClipData.newPlainText(null, path));
            }
            return true;
        });
        menu.show();
    }

    private void open(String path, long kind) {
        if (path == null) {
            return;
        }
        engine.opened(path);
        if (kind == FOLDER) {
            lookIn(path);
        } else {
            send(new Intent(Intent.ACTION_VIEW)
                    .setDataAndType(Files.address(this, path), Files.type(path)), path);
        }
    }

    private void send(Intent intent, String path) {
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        if (!new File(path).exists()) {
            Toast.makeText(this, R.string.gone, Toast.LENGTH_SHORT).show();
            return;
        }
        // The grant follows the clip, also through the system's own chooser.
        intent.setClipData(ClipData.newRawUri(null, Files.address(this, path)));
        try {
            startActivity(Intent.ACTION_SEND.equals(intent.getAction())
                    ? Intent.createChooser(intent, null) : intent);
        } catch (ActivityNotFoundException e) {
            Toast.makeText(this, R.string.no_app, Toast.LENGTH_SHORT).show();
        }
    }

    // Search inside a folder. What to look for is typed after it.
    private void lookIn(String folder) {
        query.setText(getString(R.string.path_filter, folder));
        query.setSelection(query.length());
    }

    private void hideKeyboard() {
        getSystemService(InputMethodManager.class).hideSoftInputFromWindow(query.getWindowToken(), 0);
    }

    private final class Rows extends BaseAdapter {
        final long[] facts = new long[3];

        String path(int at) {
            return page == null ? null : page.row(at, facts);
        }

        @Override
        public int getCount() {
            return page == null ? 0 : page.rows;
        }

        @Override
        public Object getItem(int at) {
            return null;
        }

        @Override
        public long getItemId(int at) {
            return at;
        }

        @Override
        public View getView(int at, View old, ViewGroup parent) {
            RowView row = old instanceof RowView r ? r : new RowView(MainActivity.this);
            String path = path(at);
            if (path != null) {
                row.show(path, facts);
            }
            return row;
        }
    }
}
