package io.github.lewisjohnvillamor.biteverything;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Typeface;
import android.os.Environment;
import android.text.TextPaint;
import android.text.TextUtils;
import android.text.format.DateFormat;
import android.text.format.Formatter;
import android.util.TypedValue;
import android.view.View;
import java.util.Date;
import java.util.Locale;

/**
 * One result, drawn by a single view. A row made of several text views is
 * measured and laid out many times over while a list is flung.
 */
final class RowView extends View {
    // In the order of `Kind` in src/index.rs.
    private static final int[] COLOURS = {
        0xFF6B7280, 0xFFB45309, 0xFF1D4ED8, 0xFF047857, 0xFF7E22CE, 0xFFBE185D, 0xFF92400E, 0xFF0F766E,
    };
    private static final int FOLDER = 1;
    static final String HOME = Environment.getExternalStorageDirectory().getPath();

    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint badge = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final TextPaint letters = new TextPaint(Paint.ANTI_ALIAS_FLAG);
    private final TextPaint title = new TextPaint(Paint.ANTI_ALIAS_FLAG);
    private final TextPaint small = new TextPaint(Paint.ANTI_ALIAS_FLAG);
    private final java.text.DateFormat dates;
    private final float unit;
    private final int height;

    private String name = "";
    private String folder = "";
    private String facts = "";
    private String mark = "";
    private String said = "";
    private float share = -1;
    private final int chosen;
    // As cut to the width there is.
    private CharSequence nameShown = "";
    private CharSequence folderShown = "";

    RowView(Context context) {
        super(context);
        unit = getResources().getDisplayMetrics().density;
        dates = DateFormat.getMediumDateFormat(context);
        chosen = context.getColor(R.color.chosen);
        fill.setColor(context.getColor(R.color.accent));
        title.setColor(context.getColor(R.color.ink));
        title.setTextSize(sp(16));
        small.setColor(context.getColor(R.color.muted));
        small.setTextSize(sp(13));
        letters.setColor(0xFFFFFFFF);
        letters.setTypeface(Typeface.DEFAULT_BOLD);
        letters.setTextAlign(Paint.Align.CENTER);
        float text = title.getFontSpacing() + small.getFontSpacing();
        height = (int) Math.ceil(Math.max(text + 22 * unit, 60 * unit));
    }

    private float sp(float size) {
        return TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_SP, size, getResources().getDisplayMetrics());
    }

    void show(String path, long[] told) {
        int cut = path.lastIndexOf('/');
        int kind = (int) told[2];
        name = path.substring(cut + 1);
        folder = shorten(path.substring(0, Math.max(cut, 0)));
        String date = told[1] == 0 ? "" : dates.format(new Date(told[1] * 1000));
        // What a folder holds is known only where it was added up.
        String size = kind == FOLDER && told[0] == 0 ? ""
                : Formatter.formatShortFileSize(getContext(), told[0]);
        facts = size.isEmpty() || date.isEmpty() ? size + date : size + " · " + date;
        mark = kind == FOLDER ? "" : extension(name);
        badge.setColor(COLOURS[kind >= 0 && kind < COLOURS.length ? kind : 0]);
        String what = kind == FOLDER ? getContext().getString(R.string.folder) + ", " : "";
        said = what + name + ", " + folder + ", " + facts;
        setContentDescription(said);
        fit();
        invalidate();
    }

    /** Mark the row as chosen, after `show`. */
    void choose(boolean is) {
        setBackgroundColor(is ? chosen : 0);
        setContentDescription(is ? getContext().getString(R.string.chosen, said) : said);
    }

    /** Fill this part of a bar beneath the row. None when less than 0. */
    void fill(float share) {
        this.share = share;
        invalidate();
    }

    static String shorten(String folder) {
        if (folder.equals(HOME)) {
            return "/";
        }
        return folder.startsWith(HOME + "/") ? folder.substring(HOME.length() + 1) : folder;
    }

    private static String extension(String name) {
        int dot = name.lastIndexOf('.');
        int length = name.length() - dot - 1;
        return dot < 1 || length < 1 || length > 4 ? "" : name.substring(dot + 1).toUpperCase(Locale.ROOT);
    }

    private float left() {
        return 72 * unit;
    }

    private float right() {
        return getWidth() - 16 * unit;
    }

    private void fit() {
        float width = right() - left();
        if (width <= 0) {
            return;
        }
        // The end of a name tells files apart as much as its start does.
        nameShown = TextUtils.ellipsize(name, title, width, TextUtils.TruncateAt.MIDDLE);
        float rest = width - small.measureText(facts) - 12 * unit;
        folderShown = TextUtils.ellipsize(folder, small, Math.max(rest, 0), TextUtils.TruncateAt.START);
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldW, int oldH) {
        fit();
    }

    @Override
    protected void onMeasure(int width, int unused) {
        setMeasuredDimension(MeasureSpec.getSize(width), height);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        float middle = getHeight() / 2f;
        float x = 16 * unit;
        float side = 40 * unit;
        float top = middle - side / 2;
        if (mark.isEmpty() && badge.getColor() == COLOURS[FOLDER]) {
            // A folder: a tab, and the body in front of it.
            canvas.drawRoundRect(x + 4 * unit, top + 7 * unit, x + 20 * unit, top + 20 * unit, 3 * unit, 3 * unit, badge);
            canvas.drawRoundRect(x + 4 * unit, top + 11 * unit, x + 36 * unit, top + 34 * unit, 3 * unit, 3 * unit, badge);
        } else {
            canvas.drawRoundRect(x, top, x + side, top + side, 8 * unit, 8 * unit, badge);
            letters.setTextSize((mark.length() > 3 ? 11 : 13) * unit);
            canvas.drawText(mark, x + side / 2, middle - (letters.ascent() + letters.descent()) / 2, letters);
        }
        float text = title.getFontSpacing() + small.getFontSpacing();
        float line = middle - text / 2 - title.ascent();
        canvas.drawText(nameShown, 0, nameShown.length(), left(), line, title);
        line += title.descent() + 2 * unit - small.ascent();
        canvas.drawText(folderShown, 0, folderShown.length(), left(), line, small);
        canvas.drawText(facts, right() - small.measureText(facts), line, small);
        if (share >= 0) {
            float end = left() + (right() - left()) * Math.min(share, 1);
            float base = getHeight() - 3 * unit;
            canvas.drawRoundRect(left(), base, Math.max(end, left() + 2 * unit), base + 2 * unit, unit, unit, fill);
        }
    }
}
