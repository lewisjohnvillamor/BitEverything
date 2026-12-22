package io.github.lewisjohnvillamor.biteverything;

import android.app.Application;

/** Holds the one engine, which outlives any screen of the app. */
public final class App extends Application {
    private Engine engine;

    Engine engine() {
        if (engine == null) {
            engine = new Engine(this);
        }
        return engine;
    }
}
