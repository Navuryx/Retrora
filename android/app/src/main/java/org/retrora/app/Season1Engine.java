package org.retrora.app;

import android.view.Surface;

/**
 * Season 1 (1.8.1) native engine. Loaded from {@code libretrora_android_engine.so} when the APK was built with the
 * engine (android/ci/android.yml). Without the library {@link #linked()} is false and Play explains the update.
 */
public final class Season1Engine {
    private static final boolean LINKED;

    static {
        boolean ok = false;
        try {
            System.loadLibrary("retrora_android_engine");
            ok = nativeLinked();
        } catch (UnsatisfiedLinkError ignored) {
            // Portal-only APKs still install; Season 1 asks the player to update.
        }
        LINKED = ok;
    }

    public static boolean linked() {
        return LINKED;
    }

    /** null on success, else why start failed. */
    public static native String nativeStart(Surface surface, int width, int height, String buildDir, String settings);

    public static native int nativeFrame(float dt, float[] axes, float[] buttons);

    public static native void nativeResize(int width, int height);

    public static native void nativeStop();

    public static native String nativeQuery(String what);

    /** null on success, else why the command failed. */
    public static native String nativeCommand(String json);

    public static native void nativeStick(float x, float y);

    public static native void nativeLook(float dx, float dy);

    public static native void nativeKey(String code, boolean down);

    public static native void nativeFire(int state);

    public static native void nativeAim(boolean on);

    public static native void nativeLift(float v);

    private static native boolean nativeLinked();

    private Season1Engine() {}
}
