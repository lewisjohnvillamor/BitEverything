package io.github.lewisjohnvillamor.biteverything;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.media.ExifInterface;
import android.util.Log;
import com.google.android.gms.tasks.Tasks;
import com.google.mlkit.vision.common.InputImage;
import com.google.mlkit.vision.text.TextRecognition;
import com.google.mlkit.vision.text.TextRecognizer;
import com.google.mlkit.vision.text.latin.TextRecognizerOptions;
import java.io.IOException;
import java.util.concurrent.TimeUnit;

/**
 * Recognises the text in the phone's pictures, one after another, on a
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
    private static final int PAUSE = 250;

    private final Engine engine;
    private final Done done;
    private volatile boolean stopped;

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
                engine.pictured(path, read(recognizer, path));
            }
        } catch (InterruptedException e) {
            // Asked to stop. The picture under way is read again next time.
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
            InputImage image = InputImage.fromBitmap(picture, turned(path));
            return Tasks.await(recognizer.process(image), 60, TimeUnit.SECONDS).getText();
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
