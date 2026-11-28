// The Android shell of FPV Recorder. The app itself is the Rust library
// (libfpv_recorder.so) and the bundled ffmpeg (libffmpeg.so); both are put
// into src/main/jniLibs by ../build.sh before Gradle runs.
plugins {
    id("com.android.application")
}

android {
    namespace = "app.fpvrecorder"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        // Working id: decide the real one before the first public build.
        applicationId = "app.fpvrecorder"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    packaging {
        jniLibs {
            // ffmpeg is started as a program from the native library folder,
            // so the libraries must be unpacked there at install time.
            useLegacyPackaging = true
            // Both are already stripped; libffmpeg.so is an executable.
            keepDebugSymbols += "**/*.so"
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("debug")
        }
    }
}
