plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "dev.unafk"
    compileSdk = 35

    defaultConfig {
        applicationId = "dev.unafk.quest"
        minSdk = 34 // Horizon OS on Quest 3/3S; required by Meta Spatial SDK
        targetSdk = 34
        versionCode = 21
        versionName = "0.2.7"
        ndk { abiFilters += "arm64-v8a" }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
}

dependencies {
    // Built by scripts/build-bridge.sh from ../tsbridge.
    implementation(files("libs/tsbridge.aar"))
    implementation(project(":shared"))
    // Immersive workspace: screens placed in 3D space (see WorkspaceActivity).
    val spatial = "0.15.0"
    implementation("com.meta.spatial:meta-spatial-sdk:$spatial")
    implementation("com.meta.spatial:meta-spatial-sdk-toolkit:$spatial")
    implementation("com.meta.spatial:meta-spatial-sdk-vr:$spatial")
    implementation("com.meta.spatial:meta-spatial-sdk-isdk:$spatial")
}
