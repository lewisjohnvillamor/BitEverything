package io.github.lewisjohnvillamor.biteverything;

import android.app.Activity;
import android.graphics.Typeface;
import android.os.Bundle;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.style.BulletSpan;
import android.text.style.RelativeSizeSpan;
import android.text.style.StyleSpan;
import android.widget.TextView;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.UncheckedIOException;
import java.nio.charset.StandardCharsets;

/**
 * The privacy policy, from docs/privacy-android.md, which the website shows as
 * well. It is in the app, which cannot go online, and needs no access to files.
 */
public final class PrivacyActivity extends Activity {
    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        setContentView(R.layout.privacy);
        Screen.keepClear(findViewById(R.id.root));
        findViewById(R.id.back).setOnClickListener(v -> finish());
        try (InputStream in = getAssets().open("privacy-android.md")) {
            ByteArrayOutputStream all = new ByteArrayOutputStream();
            byte[] some = new byte[1 << 13];
            for (int n; (n = in.read(some)) > 0;) {
                all.write(some, 0, n);
            }
            String text = new String(all.toByteArray(), StandardCharsets.UTF_8);
            this.<TextView>findViewById(R.id.policy).setText(styled(text));
        } catch (IOException e) {
            // It is part of the app.
            throw new UncheckedIOException(e);
        }
    }

    // As much Markdown as the policy uses: headings, lists, bold and code.
    private CharSequence styled(String text) {
        float dense = getResources().getDisplayMetrics().density;
        SpannableStringBuilder out = new SpannableStringBuilder();
        boolean listed = false;
        for (String line : text.split("\n")) {
            if (line.isEmpty()) {
                continue;
            }
            boolean item = line.startsWith("- ");
            int level = line.startsWith("## ") ? 2 : line.startsWith("# ") ? 1 : 0;
            if (out.length() > 0) {
                out.append(item && listed ? "\n" : "\n\n");
            }
            listed = item;
            int from = out.length();
            String[] parts = line.substring(level > 0 ? level + 1 : item ? 2 : 0).replace("`", "").split("\\*\\*");
            for (int i = 0; i < parts.length; i++) {
                int start = out.length();
                out.append(parts[i]);
                if (i % 2 == 1) {
                    mark(out, new StyleSpan(Typeface.BOLD), start);
                }
            }
            if (level > 0) {
                mark(out, new StyleSpan(Typeface.BOLD), from);
                mark(out, new RelativeSizeSpan(level == 1 ? 1.35f : 1.15f), from);
            } else if (item) {
                mark(out, new BulletSpan(Math.round(10 * dense)), from);
            }
        }
        return out;
    }

    private static void mark(SpannableStringBuilder out, Object with, int from) {
        out.setSpan(with, from, out.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
    }
}
