package io.github.cfraz89.slipstream.aa;

/** Host regression of the same retry arithmetic used by AndroidAuto.kt. */
public final class AaRecoveryPolicyTest {
    public static void main(String[] args) {
        if (AaRecoveryPolicy.delayMs(0) != 3000L) throw new AssertionError("initial");
        if (AaRecoveryPolicy.delayMs(1) != 4000L) throw new AssertionError("first failure");
        if (AaRecoveryPolicy.delayMs(2) != 5000L) throw new AssertionError("second failure");
        int failures = 0;
        for (int i = 0; i < 100000; ++i) {
            failures = AaRecoveryPolicy.nextFailure(failures);
            long delay = AaRecoveryPolicy.delayMs(failures);
            if (delay < 3000L || delay > 5000L) throw new AssertionError("retry bound");
        }
        if (failures != 3 || AaRecoveryPolicy.delayMs(Integer.MAX_VALUE) != 5000L)
            throw new AssertionError("saturation");
        if (AaRecoveryPolicy.delayMs(-1) != 3000L) throw new AssertionError("negative");
        System.out.println("TEST28 AA retry policy: passed 100000 recoveries");
    }
}
