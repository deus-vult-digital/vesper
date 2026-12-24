import java.io.File

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
    id("org.jetbrains.kotlin.plugin.serialization")
}

// Keep Android versionName aligned with daemon/Cargo.toml.
val cargoVersion: String = run {
    val cargoFile = rootProject.file("../daemon/Cargo.toml")
    if (cargoFile.exists()) {
        val match = Regex("""^version\s*=\s*"([^"]+)"""", RegexOption.MULTILINE)
            .find(cargoFile.readText())
        match?.groupValues?.get(1) ?: "0.17.1"
    } else {
        "0.17.1"
    }
}

val computedVersionCode: Int = run {
    val parts = cargoVersion.substringBefore("-").split(".").mapNotNull { it.toIntOrNull() }
    val major = parts.getOrElse(0) { 0 }
    val minor = parts.getOrElse(1) { 17 }
    val patch = parts.getOrElse(2) { 0 }
    major * 10000 + minor * 100 + patch
}

android {
    namespace = "dev.deusvult.vesper"
    compileSdk = 35

    defaultConfig {
        applicationId = "dev.deusvult.vesper"
        minSdk = 29
        targetSdk = 35
        versionCode = computedVersionCode
        versionName = cargoVersion

        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
        }

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    val keystorePath = System.getenv("VESPER_KEYSTORE_PATH")
    val keystorePassword = System.getenv("VESPER_KEYSTORE_PASSWORD")
    val keyAliasName = System.getenv("VESPER_KEY_ALIAS")
    val keyPasswordVal = System.getenv("VESPER_KEY_PASSWORD")

    signingConfigs {
        if (!keystorePath.isNullOrBlank() && File(keystorePath).exists() && !keystorePassword.isNullOrBlank()) {
            create("release") {
                storeFile = File(keystorePath)
                storePassword = keystorePassword
                keyAlias = keyAliasName ?: "vesper"
                keyPassword = keyPasswordVal ?: keystorePassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            val relConfig = signingConfigs.findByName("release")
            if (relConfig != null) {
                signingConfig = relConfig
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
        unitTests.all {
            val hostLibDir = rootProject.file("../daemon/target/debug").absolutePath
            it.systemProperty("jna.library.path", hostLibDir)
        }
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("androidx.activity:activity-compose:1.9.3")

    val composeBom = platform("androidx.compose:compose-bom:2024.10.01")
    implementation(composeBom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.compose.material3:material3")

    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.7.3")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")

    // UniFFI Kotlin bindings depend on JNA AAR on Android.
    implementation("net.java.dev.jna:jna:5.15.0@aar")

    // Unit tests (JVM + native host JNA for exercising real Rust vesper-core).
    testImplementation("junit:junit:4.13.2")
    testImplementation("net.java.dev.jna:jna:5.15.0")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.9.0")
}
