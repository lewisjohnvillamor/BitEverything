package io.github.lewisjohnvillamor.biteverything;

import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.ComponentName;
import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import java.util.concurrent.TimeUnit;

/** Reads new pictures now and then, only while the phone is charging. */
public final class PictureJob extends JobService {
    private static final int ID = 1;

    private PictureReader reader;

    static void schedule(Context context) {
        JobScheduler jobs = context.getSystemService(JobScheduler.class);
        for (JobInfo job : jobs.getAllPendingJobs()) {
            if (job.getId() == ID) {
                return;
            }
        }
        jobs.schedule(new JobInfo.Builder(ID, new ComponentName(context, PictureJob.class))
                .setRequiresCharging(true)
                .setPeriodic(TimeUnit.HOURS.toMillis(1))
                .setPersisted(true)
                .build());
    }

    static void cancel(Context context) {
        context.getSystemService(JobScheduler.class).cancel(ID);
    }

    @Override
    public boolean onStartJob(JobParameters job) {
        Engine engine = ((App) getApplication()).engine();
        if (!engine.readsPictures() || !Engine.allowed(this)) {
            return false;
        }
        engine.start();
        PictureReader[] mine = new PictureReader[1];
        mine[0] = new PictureReader(engine, all -> new Handler(Looper.getMainLooper()).post(() -> {
            // Stopped jobs are seen to below.
            if (reader == mine[0]) {
                reader = null;
                engine.pause();
                jobFinished(job, false);
            }
        }));
        reader = mine[0];
        reader.start();
        return true;
    }

    @Override
    public boolean onStopJob(JobParameters job) {
        if (reader != null) {
            reader.end();
            reader = null;
            ((App) getApplication()).engine().pause();
        }
        return true;
    }
}
