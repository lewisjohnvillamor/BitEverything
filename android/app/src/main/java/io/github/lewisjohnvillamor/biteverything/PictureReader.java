package io.github.lewisjohnvillamor.biteverything;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.graphics.pdf.PdfRenderer;
import android.media.ExifInterface;
import android.os.ParcelFileDescriptor;
import android.util.Log;
import com.google.android.gms.tasks.Tasks;
import com.google.mlkit.vision.common.InputImage;
import com.google.mlkit.vision.text.TextRecognition;
import com.google.mlkit.vision.text.TextRecognizer;
import com.google.mlkit.vision.text.latin.TextRecognizerOptions;
import java.io.File;
import java.io.IOException;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;

/**
 * Recognises the text in the phone's pictures and scanned PDFs, one after
 * another, on a
 * thread of its own, with the model that comes with the app. Whatever was
 * read is kept, so it can stop at any time and go on later.
 */
final class PictureReader extends Thread {
    /** Told on the reader's thread, once: whether every picture is read. */
    interface Done {
        void done(boolean all);
    }

    // Halved while its longer side stays at least this long. Text a person
    // can read in the whole picture is still large enough then.
    private static final int SIDE = 1600;
    // The shorter side of a page as it is drawn, unless the longer one would
    // get longer than that.
    private static final float PAGE = 1600;
    private static final float LONGEST = 4400;
    private static final int PAUSE = 250;

    private final Engine engine;
    private final Done done;
    private volatile boolean stopped;
    // The PDF whose pages are being read, and its path. Only for this thread.
    private PdfRenderer pdf;
    private String open;

    PictureReader(Engine engine, Done done) {
        super("pictures");
        this.engine = engine;
        this.done = done;
        setPriority(MIN_PRIORITY);
    }

    void end() {
        stopped = true;
        interrupt();
    }

    @Override
    public void run() {
        // The screen and the job may each start one. They take turns.
        synchronized (PictureReader.class) {
            done.done(!stopped && readAll());
        }
    }

    private boolean readAll() {
        engine.prepareReading();
        try (TextRecognizer recognizer = TextRecognition.getClient(TextRecognizerOptions.DEFAULT_OPTIONS)) {
            while (!stopped && engine.readsPictures()) {
                String path = engine.nextPicture();
                if (path == null) {
                    return true;
                }
                if (path.isEmpty()) {
                    Thread.sleep(PAUSE);
                    continue;
                }
                // The page of a PDF, or 0 for a picture, and then the path.
                int cut = path.indexOf(' ');
                int page = Integer.parseInt(path.substring(0, cut));
                path = path.substring(cut + 1);
                if (page > 0) {
                    String text = scan(recognizer, path, page);
                    engine.pictured(text, pdf == null ? 0 : pdf.getPageCount());
                } else {
                    engine.pictured(read(recognizer, path), 0);
                }
            }
        } catch (InterruptedException e) {
            // Asked to stop. The picture under way is read again next time.
        } finally {
            close();
        }
        engine.leavePicture();
        return false;
    }

    private static String read(TextRecognizer recognizer, String path) throws InterruptedException {
        Bitmap picture = null;
        try {
            BitmapFactory.Options how = new BitmapFactory.Options();
            how.inJustDecodeBounds = true;
            BitmapFactory.decodeFile(path, how);
            int side = Math.max(how.outWidth, how.outHeight);
            // The least the recogniser takes.
            if (Math.min(how.outWidth, how.outHeight) < 32) {
                return "";
            }
            how.inJustDecodeBounds = false;
            how.inSampleSize = 1;
            while (side / (how.inSampleSize * 2) >= SIDE) {
                how.inSampleSize *= 2;
            }
            picture = BitmapFactory.decodeFile(path, how);
            if (picture == null) {
                return "";
            }
            return recognise(recognizer, picture, turned(path));
        } catch (InterruptedException e) {
            throw e;
        } catch (Exception | OutOfMemoryError e) {
            // Broken or too large. It counts as a picture without text.
            Log.w("BitEverything", "A picture could not be read", e);
            return "";
        } finally {
            if (picture != null) {
                picture.recycle();
            }
        }
    }

    private static String recognise(TextRecognizer recognizer, Bitmap picture, int turned)
            throws InterruptedException, ExecutionException, TimeoutException {
        InputImage image = InputImage.fromBitmap(picture, turned);
        return Tasks.await(recognizer.process(image), 60, TimeUnit.SECONDS).getText();
    }

    // Page `number`, counted from 1, drawn as a picture and read.
    private String scan(TextRecognizer recognizer, String path, int number) throws InterruptedException {
        Bitmap picture = null;
        try {
            if (!path.equals(open)) {
                close();
                ParcelFileDescriptor file =
                        ParcelFileDescriptor.open(new File(path), ParcelFileDescriptor.MODE_READ_ONLY);
                try {
                    // From here on it closes the file as well.
                    pdf = new PdfRenderer(file);
                } catch (IOException | RuntimeException e) {
                    file.close();
                    throw e;
                }
                open = path;
            }
            if (number > pdf.getPageCount()) {
                return "";
            }
            try (PdfRenderer.Page page = pdf.openPage(number - 1)) {
                float across = Math.max(Math.min(page.getWidth(), page.getHeight()), 1);
                float along = Math.max(Math.max(page.getWidth(), page.getHeight()), 1);
                // About 190 dots an inch of a letter.
                float scale = Math.min(PAGE / across, LONGEST / along);
                picture = Bitmap.createBitmap(Math.max((int) (page.getWidth() * scale), 32),
                        Math.max((int) (page.getHeight() * scale), 32), Bitmap.Config.ARGB_8888);
                // What a page leaves clear is paper.
                picture.eraseColor(Color.WHITE);
                page.render(picture, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY);
            }
            return recognise(recognizer, picture, 0);
        } catch (InterruptedException e) {
            throw e;
        } catch (Exception | OutOfMemoryError e) {
            // Broken, or behind a password. It counts as a page without text.
            Log.w("BitEverything", "A page could not be read", e);
            return "";
        } finally {
            if (picture != null) {
                picture.recycle();
            }
        }
    }

    private void close() {
        if (pdf != null) {
            pdf.close();
            pdf = null;
        }
        open = null;
    }

    // How far to turn a photo to stand upright.
    private static int turned(String path) {
        try {
            int how = new ExifInterface(path).getAttributeInt(
                    ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL);
            return switch (how) {
                case ExifInterface.ORIENTATION_ROTATE_90 -> 90;
                case ExifInterface.ORIENTATION_ROTATE_180 -> 180;
                case ExifInterface.ORIENTATION_ROTATE_270 -> 270;
                default -> 0;
            };
        } catch (IOException | RuntimeException e) {
            return 0;
        }
    }
}
