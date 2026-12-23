package io.github.lewisjohnvillamor.biteverything;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.media.MediaScannerConnection;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.TextView;
import android.widget.Toast;
import java.io.File;
import java.io.IOException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * What a person does with files. The work itself is in core/src/files.rs and
 * runs one batch at a time, off the main thread.
 */
final class Actions {
    private static final int UNDO = 8000;
    private static final int SOON = 400;
    /** More than this do not fit in what one app may hand to another. */
    private static final int SHARED = 500;
    private static final ExecutorService WORK = Executors.newSingleThreadExecutor();

    /** Does one thing with one path, and returns where that is then. */
    interface Step {
        String take(String path) throws IOException;
    }

    /** What to do once a batch is over, with what became of each. */
    interface Done {
        void with(List<String> before, List<String> after);
    }

    private final Activity on;
    private final Engine engine;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final View notice;
    private final TextView said;
    private final View undo;
    private final Runnable hide = this::hush;

    /** `on` shows the `notice` layout somewhere. */
    Actions(Activity on, Engine engine) {
        this.on = on;
        this.engine = engine;
        notice = on.findViewById(R.id.notice);
        said = on.findViewById(R.id.said);
        undo = on.findViewById(R.id.undo);
    }

    void open(String path) {
        send(new Intent(Intent.ACTION_VIEW)
                .setDataAndType(Files.address(on, path), Files.type(path)), List.of(path));
    }

    void share(List<String> paths) {
        if (paths.size() > SHARED) {
            Toast.makeText(on, on.getString(R.string.too_many, SHARED), Toast.LENGTH_LONG).show();
            return;
        }
        String type = Files.type(paths.get(0));
        ArrayList<Uri> all = new ArrayList<>();
        for (String path : paths) {
            all.add(Files.address(on, path));
            if (!Files.type(path).equals(type)) {
                type = "*/*";
            }
        }
        Intent intent = all.size() == 1
                ? new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, all.get(0))
                : new Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, all);
        send(intent.setType(type), paths);
    }

    private void send(Intent intent, List<String> paths) {
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        // The grant follows the clip, also through the system's own chooser.
        ClipData clip = null;
        for (String path : paths) {
            if (!new File(path).exists()) {
                Toast.makeText(on, R.string.gone, Toast.LENGTH_SHORT).show();
                return;
            }
            Uri address = Files.address(on, path);
            if (clip == null) {
                clip = ClipData.newRawUri(null, address);
            } else {
                clip.addItem(new ClipData.Item(address));
            }
        }
        intent.setClipData(clip);
        try {
            on.startActivity(Intent.ACTION_VIEW.equals(intent.getAction())
                    ? intent : Intent.createChooser(intent, null));
        } catch (ActivityNotFoundException e) {
            Toast.makeText(on, R.string.no_app, Toast.LENGTH_SHORT).show();
        }
    }

    void rename(String path, Runnable then) {
        if (!mayWrite()) {
            return;
        }
        File file = new File(path);
        EditText name = field(file.getName());
        int dot = file.isDirectory() ? -1 : file.getName().lastIndexOf('.');
        name.setSelection(0, dot > 0 ? dot : name.length());
        AlertDialog ask = ask(R.string.rename, R.string.rename, name);
        ask.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            String to = name.getText().toString();
            WORK.execute(() -> {
                try {
                    String now = engine.rename(path, to);
                    main.post(() -> {
                        ask.dismiss();
                        changed(List.of(path, now));
                        if (!now.equals(path)) {
                            say(on.getString(R.string.renamed, new File(now).getName()), () -> run(R.string.undoing,
                                    List.of(now), p -> engine.rename(p, file.getName()), null));
                        }
                        then.run();
                    });
                } catch (IOException e) {
                    main.post(() -> wrong(name, e.getMessage()));
                }
            });
        });
    }

    void trash(List<String> paths, Runnable then) {
        if (!mayWrite()) {
            return;
        }
        then.run();
        run(R.string.trashing, paths, engine::trash, (before, after) ->
                say(count(R.plurals.trashed, after.size()), () -> run(R.string.undoing, after, engine::restore, null)));
    }

    /** Move or copy to a folder the person picks. */
    void place(List<String> paths, boolean cut, Runnable then) {
        if (!mayWrite()) {
            return;
        }
        new Folders(on, engine, cut, folder -> {
            then.run();
            run(cut ? R.string.moving : R.string.copying, paths, p -> engine.place(p, folder, cut), (before, after) -> {
                String to = RowView.shorten(folder);
                String text = count(cut ? R.plurals.moved : R.plurals.copied, after.size()) + " " + to;
                // Back to where each one was, or to the trash with the copies.
                say(text, () -> run(R.string.undoing, after, cut
                        ? p -> engine.place(p, new File(before.get(after.indexOf(p))).getParent(), true)
                        : engine::trash, null));
            });
        }).show();
    }

    void restore(List<String> paths, Runnable then) {
        run(R.string.undoing, paths, engine::restore, (before, after) -> {
            say(count(R.plurals.restored, after.size()), null);
            then.run();
        });
    }

    /** For good. The person was asked. */
    void delete(List<String> paths, Runnable then) {
        run(R.string.deleting, paths, p -> {
            engine.delete(p);
            return p;
        }, (before, after) -> then.run());
    }

    /** Take `step` with each path, and say what went wrong with any. */
    private void run(int what, List<String> paths, Step step, Done done) {
        hush();
        boolean[] stop = {false};
        AlertDialog wait = new AlertDialog.Builder(on)
                .setMessage(on.getString(what, 1, paths.size()))
                .setCancelable(false)
                .setNegativeButton(R.string.stop, (d, w) -> {
                    stop[0] = true;
                    Engine.stop(true);
                })
                .create();
        // What is quick shows nothing.
        Runnable show = () -> {
            if (!on.isFinishing() && !on.isDestroyed()) {
                wait.show();
            }
        };
        main.postDelayed(show, SOON);
        WORK.execute(() -> {
            Engine.stop(false);
            List<String> before = new ArrayList<>();
            List<String> after = new ArrayList<>();
            List<String> wrong = new ArrayList<>();
            long told = 0;
            for (int i = 0; i < paths.size() && !stop[0]; i++) {
                String path = paths.get(i);
                long now = System.nanoTime();
                if (now - told > 100_000_000L) {
                    told = now;
                    String text = on.getString(what, i + 1, paths.size());
                    main.post(() -> wait.setMessage(text));
                }
                try {
                    String at = step.take(path);
                    before.add(path);
                    after.add(at);
                } catch (IOException e) {
                    wrong.add(new File(path).getName() + ": " + e.getMessage());
                }
            }
            List<String> touched = new ArrayList<>(before);
            touched.addAll(after);
            main.post(() -> {
                main.removeCallbacks(show);
                changed(touched);
                if (on.isFinishing() || on.isDestroyed()) {
                    return;
                }
                wait.dismiss();
                if (done != null && !after.isEmpty()) {
                    done.with(before, after);
                }
                if (!wrong.isEmpty() && !stop[0]) {
                    int left = wrong.size() - 5;
                    String text = String.join("\n\n", wrong.subList(0, Math.min(5, wrong.size())));
                    new AlertDialog.Builder(on)
                            .setTitle(count(R.plurals.failed, wrong.size()))
                            .setMessage(left > 0 ? text + "\n\n" + on.getString(R.string.and_more, left) : text)
                            .setPositiveButton(android.R.string.ok, null)
                            .show();
                }
            });
        });
    }

    // Before Android 11, galleries learn of a change only when told.
    private void changed(List<String> paths) {
        if (Build.VERSION.SDK_INT < 30 && !paths.isEmpty()) {
            MediaScannerConnection.scanFile(on.getApplicationContext(), paths.toArray(new String[0]), null, null);
        }
    }

    // Up to Android 10 changing files is asked for apart, when first needed.
    private boolean mayWrite() {
        if (Build.VERSION.SDK_INT >= 30 || on.checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE)
                == PackageManager.PERMISSION_GRANTED) {
            return true;
        }
        on.requestPermissions(new String[] {Manifest.permission.WRITE_EXTERNAL_STORAGE}, 2);
        return false;
    }

    private String count(int plural, int n) {
        return on.getResources().getQuantityString(plural, n, n);
    }

    /** Say something at the bottom for a while, with a way back if any. */
    void say(String text, Runnable back) {
        main.removeCallbacks(hide);
        said.setText(text);
        undo.setVisibility(back == null ? View.GONE : View.VISIBLE);
        undo.setOnClickListener(v -> {
            hush();
            back.run();
        });
        notice.setVisibility(View.VISIBLE);
        said.announceForAccessibility(text);
        main.postDelayed(hide, UNDO);
    }

    private void hush() {
        main.removeCallbacks(hide);
        notice.setVisibility(View.GONE);
    }

    // What is wrong shows only while the field has the focus.
    private static void wrong(EditText name, String why) {
        name.requestFocus();
        name.setError(why);
    }

    private EditText field(String text) {
        EditText name = new EditText(on);
        name.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        name.setText(text);
        return name;
    }

    // A question with one line to type. The caller sets what its button does.
    private AlertDialog ask(int title, int yes, EditText name) {
        int side = (int) (20 * on.getResources().getDisplayMetrics().density);
        FrameLayout frame = new FrameLayout(on);
        frame.setPadding(side, side / 2, side, 0);
        frame.addView(name, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        AlertDialog ask = new AlertDialog.Builder(on)
                .setTitle(title)
                .setView(frame)
                .setPositiveButton(yes, null)
                .setNegativeButton(R.string.cancel, null)
                .create();
        ask.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
        ask.show();
        name.requestFocus();
        name.setImeOptions(EditorInfo.IME_ACTION_DONE);
        name.setOnEditorActionListener((v, action, event) -> ask.getButton(AlertDialog.BUTTON_POSITIVE).performClick());
        return ask;
    }

    /** Picks a folder, starting from the storages there are. */
    final class Folders {
        interface Picked {
            void folder(String path);
        }

        private final List<String> roots;
        private final boolean cut;
        private final Picked picked;
        private AlertDialog dialog;
        private File at;

        Folders(Activity on, Engine engine, boolean cut, Picked picked) {
            roots = Arrays.asList(engine.roots());
            this.cut = cut;
            this.picked = picked;
            String last = engine.lastFolder();
            at = last != null && new File(last).isDirectory() ? new File(last)
                    : roots.size() == 1 ? new File(roots.get(0)) : null;
        }

        void show() {
            List<File> inside = new ArrayList<>();
            boolean top = at == null || roots.contains(at.getPath());
            if (at == null) {
                for (String root : roots) {
                    inside.add(new File(root));
                }
            } else {
                File[] all = at.listFiles(f -> f.isDirectory() && !f.getName().startsWith("."));
                if (all != null) {
                    Arrays.sort(all, (a, b) -> a.getName().compareToIgnoreCase(b.getName()));
                    inside.addAll(Arrays.asList(all));
                }
            }
            boolean up = at != null && !(top && roots.size() == 1);
            List<String> names = new ArrayList<>();
            if (up) {
                names.add("‹ " + on.getString(R.string.up));
            }
            for (File f : inside) {
                names.add(at == null ? storage(f.getPath()) : f.getName());
            }
            if (dialog != null) {
                dialog.dismiss();
            }
            AlertDialog.Builder ask = new AlertDialog.Builder(on)
                    .setTitle(at == null ? on.getString(R.string.pick)
                            : top ? storage(at.getPath()) : RowView.shorten(at.getPath()))
                    .setItems(names.toArray(new String[0]), (d, which) -> {
                        at = up && which == 0 ? top ? null : at.getParentFile() : inside.get(which - (up ? 1 : 0));
                        show();
                    })
                    .setNegativeButton(R.string.cancel, null);
            if (at != null) {
                ask.setNeutralButton(R.string.new_folder, (d, w) -> create());
                ask.setPositiveButton(cut ? R.string.move_here : R.string.copy_here, (d, w) -> {
                    engine.setLastFolder(at.getPath());
                    picked.folder(at.getPath());
                });
            }
            dialog = ask.show();
        }

        private String storage(String root) {
            return root.equals(RowView.HOME) ? on.getString(R.string.phone) : new File(root).getName();
        }

        private void create() {
            EditText name = field("");
            AlertDialog ask = ask(R.string.new_folder, R.string.create, name);
            ask.setOnCancelListener(d -> show());
            ask.getButton(AlertDialog.BUTTON_NEGATIVE).setOnClickListener(v -> ask.cancel());
            ask.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
                String text = name.getText().toString().trim();
                File made = new File(at, text);
                if (text.isEmpty() || text.contains("/") || text.startsWith(".") || !made.mkdir()) {
                    wrong(name, on.getString(made.exists() && !text.isEmpty() ? R.string.exists : R.string.bad_name));
                    return;
                }
                ask.dismiss();
                at = made;
                show();
            });
        }
    }
}
