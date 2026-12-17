// unafk: the same remote desktop for a phone or tablet with a monitor,
// keyboard and mouse plugged in.
plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "dev.unafk.android"
    compileSdk = 35

    defaultConfig {
        applicationId = "dev.unafk.android"
        minSdk = 29
        targetSdk = 35
        versionCode = 20
        versionName = "0.2.6"
        ndk { abiFilters += "arm64-v8a" }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
}

dependencies {
    implementation(project(":shared"))
    // Built by scripts/build-bridge.sh from ../tsbridge.
    implementation(files("../app/libs/tsbridge.aar"))
}
