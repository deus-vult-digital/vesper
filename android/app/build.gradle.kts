plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
    id("org.jetbrains.kotlin.plugin.serialization")
}

// Keep Android versionName aligned with daemon/Cargo.toml.
val cargoVersion: String = Regex("""^version\s*=\s*"([^"]+)"""", RegexOption.MULTILINE)
    .find(rootProject.file("../daemon/Cargo.toml").readText())
    ?.groupValues?.get(1)
    ?: error("No version found in daemon/Cargo.toml")

val computedVersionCode: Int = run {
    val (major, minor, patch) = cargoVersion.substringBefore("-").split(".").map { it.toInt() }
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
    }

    // An unset GitHub secret arrives as an empty string, so blank counts as missing.
    fun setting(name: String) = System.getenv(name)?.takeIf { it.isNotBlank() }
    val keystorePath = setting("VESPER_KEYSTORE_PATH")
    val keystorePassword = setting("VESPER_KEYSTORE_PASSWORD")
    val keyAliasName = setting("VESPER_KEY_ALIAS")
    val keyPasswordVal = setting("VESPER_KEY_PASSWORD")

    signingConfigs {
        if (keystorePath != null && File(keystorePath).exists() && keystorePassword != null) {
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
            signingConfig = signingConfigs.findByName("release")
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
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    // Not used directly. Without it, Compose brings in the older lifecycle 2.8.3.
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("androidx.activity:activity-compose:1.9.3")

    val composeBom = platform("androidx.compose:compose-bom:2024.10.01")
    implementation(composeBom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.material3:material3")

    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.7.3")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")

    // UniFFI Kotlin bindings depend on JNA AAR on Android.
    implementation("net.java.dev.jna:jna:5.15.0@aar")

    // Unit tests (JVM + native host JNA for exercising real Rust vesper-core).
    testImplementation("junit:junit:4.13.2")
    testImplementation("net.java.dev.jna:jna:5.15.0")
}
