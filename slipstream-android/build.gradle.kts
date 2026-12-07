plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.android.library) apply false
    alias(libs.plugins.compose) apply false
}

allprojects {
    layout.buildDirectory = rootDir.resolve("../target/gradle/$name")
}

// The native core, cross-built with the NDK, for both apps' jniLibs.
val nativeLibs: File = layout.buildDirectory.dir("cargo-jni").get().asFile
extra["nativeLibs"] = nativeLibs
tasks.register<Exec>("cargoNdk") {
    val repo = rootDir.parentFile
    val toolchain = rootDir.resolve("toolchain")
    workingDir = repo
    environment("CARGO_TARGET_DIR", repo.resolve("target/gradle-cargo"))
    environment("CMAKE_TOOLCHAIN_FILE_aarch64_linux_android", toolchain.resolve("ndk.cmake"))
    // fdk-aac's log/log.h, which the NDK hasn't.
    environment("CFLAGS_aarch64_linux_android", "-I${toolchain.resolve("include")}")
    environment("CXXFLAGS_aarch64_linux_android", "-I${toolchain.resolve("include")}")
    commandLine(
        "cargo", "ndk", "-t", "arm64-v8a", "--platform", "30", "-o", nativeLibs,
        "build", "--release", "-p", "slipstream-android",
    )
    // TEST25 defaults to the tested experimental profile. Build with
    // -PpcmBufferExperiment=false for an otherwise identical baseline APK.
    if (providers.gradleProperty("pcmBufferExperiment").orElse("true").get().toBoolean()) {
        args("--features", "pcm-buffer-experiment")
    }
    // TEST27 changes the advertised MainHighAudio latency only.
    // -PbmwMediaLatency1000=false restores the TEST26 100ms setting.
    if (providers.gradleProperty("bmwMediaLatency1000").orElse("true").get().toBoolean()) {
        args("--features", "bmw-media-latency-1000")
    }
    outputs.dir(nativeLibs)
    // Cargo knows what's changed.
    outputs.upToDateWhen { false }
}
