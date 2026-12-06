# NotShizuku TEST 01

Experimental single-APK display service, based on BMW TEST 24. The Android package name is unchanged so the APK updates the current Slipstream install if signed with the same key. The launcher label is NotShizuku.

## Scope

This is not a full fork of the Shizuku manager. It uses the existing Slipstream display service and typed AIDL; a separately authorized ADB shell starts it. No root, no exploit, no automatic ADB pairing, no remote server and no generic command endpoint. The original Shizuku client is retained as a fallback for regression isolation. CarPlay transport, audio codecs, and BMW safety guards are unchanged.

The shell entry point refuses any UID other than 2000. The registration provider requires the system cross-user permission and separately checks the caller UID. The new service's transactions are restricted to the installed application's UID; grants and notification listener changes are restricted to Slipstream itself. App process death ends the shell service. This does not claim to support secondary Android users or work profiles.

## Parked / bench activation

1. Install the TEST 01 artifact, verify it is the experimental NotShizuku build, and open the app.
2. Stop the original Shizuku server for the standalone test. Do not remove it until testing is finished.
3. Connect an ADB host that you have explicitly authorized on your own phone. From that host run:

```sh
adb devices
adb shell 'CLASSPATH="$(pm path io.github.cfraz89.slipstream | head -n 1 | cut -d: -f2-)" app_process /system/bin --nice-name=notshizuku io.github.cfraz89.slipstream.NotShizukuMain'
```

Keep this terminal open for TEST 01. Expect `NOTSHIZUKU TEST01: running uid=2000`. In a second terminal:

```sh
adb logcat -d -s NotShizuku slipstream
```

Expect `NOTSHIZUKU TEST01: shell Binder attached` in the app process. Return to NotShizuku and check the setup state. Test the display preview first; only then test the BMW while parked: connection, screen, touch, media playback, steering controls and disconnect/reconnect. If start fails, collect the shell exception and the Android log. No physical-device validation has been performed by CI.

If the app process is stopped or the phone reboots, run the activation command again. Automatic Wireless ADB pairing is a separate subsequent test. Do not change the BMW handshake or audio pipeline to diagnose service startup.

## Attribution

Architecture reference: [Shizuku](https://github.com/RikkaApps/Shizuku) and [Shizuku-API](https://github.com/RikkaApps/Shizuku-API), Apache-2.0. Existing Slipstream Shizuku libraries remain under their original terms. NotShizuku is an experimental independent name, not an official Shizuku release.
