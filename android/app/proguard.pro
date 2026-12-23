# Called by name from the engine. See core/src/bridge.rs.
-keep class io.github.lewisjohnvillamor.biteverything.Engine {
    native <methods>;
    void found(long, long, long, int, long, int, boolean, java.lang.String);
    void indexed(long, boolean);
}
