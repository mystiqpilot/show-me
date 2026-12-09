// The Android shell of Show Me. The app itself is the Rust library
// (libshow_me.so) and the bundled ffmpeg (libffmpeg.so); both are put
// into src/main/jniLibs by ../build.sh before Gradle runs.
plugins {
    id("com.android.application")
}

android {
    namespace = "tools.apachi.showme"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        applicationId = "tools.apachi.showme"
        minSdk = 26
        targetSdk = 36
        versionCode = 4
        versionName = "0.4.0"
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
