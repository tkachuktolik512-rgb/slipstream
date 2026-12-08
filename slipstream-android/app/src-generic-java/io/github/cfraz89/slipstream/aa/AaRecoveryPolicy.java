package io.github.cfraz89.slipstream.aa;

/** A failed session never exhausts recovery; only its generation owner may stop it. */
public final class AaRecoveryPolicy {
    private AaRecoveryPolicy() {}
    public static int nextFailure(int previous) {
        return Math.min(Math.max(previous, 0), 2) + 1;
    }
    public static long delayMs(int failures) {
        return 3000L + Math.min(Math.max(failures, 0), 2) * 1000L;
    }
}
