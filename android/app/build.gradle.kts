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
        versionCode = 10
        versionName = "0.6.4"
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

    // Releases are signed with Show Me's own key when SHOWME_KEYSTORE names
    // it (a PKCS12 file whose one password is SHOWME_KEYSTORE_PASSWORD);
    // without it, with the debug key. tools/release.sh checks which one it was.
    val releaseKey = System.getenv("SHOWME_KEYSTORE")?.takeIf { it.isNotEmpty() }
    signingConfigs {
        if (releaseKey != null) {
            create("release") {
                storeFile = file(releaseKey)
                storeType = "PKCS12"
                storePassword = System.getenv("SHOWME_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("SHOWME_KEY_ALIAS") ?: "show-me"
                keyPassword = System.getenv("SHOWME_KEYSTORE_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName(if (releaseKey != null) "release" else "debug")
        }
    }
}
