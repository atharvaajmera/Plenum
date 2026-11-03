import java.util.Properties
import java.io.FileInputStream
import org.gradle.api.GradleException

plugins {
    id("com.android.application")
    id("kotlin-android")
    // The Flutter Gradle Plugin must be applied after the Android and Kotlin Gradle plugins.
    id("dev.flutter.flutter-gradle-plugin")
}

val localPropertiesFile = rootProject.file("local.properties")
val localProperties = Properties()
if (localPropertiesFile.exists()) {
    FileInputStream(localPropertiesFile).use { localProperties.load(it) }
}

val keystorePropertiesFile = rootProject.file("key.properties")
val keystoreProperties = Properties()
if (keystorePropertiesFile.exists()) {
    FileInputStream(keystorePropertiesFile).use { keystoreProperties.load(it) }
}
val allowDebugRelease = providers.gradleProperty("allowDebugRelease").orNull == "true" ||
    localProperties.getProperty("allowDebugRelease") == "true"

android {
    namespace = "com.plenum.mobile"
    compileSdk = flutter.compileSdkVersion
    ndkVersion = flutter.ndkVersion

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    defaultConfig {
        applicationId = "com.plenum.mobile"
        minSdk = flutter.minSdkVersion
        targetSdk = flutter.targetSdkVersion
        versionCode = flutter.versionCode
        versionName = flutter.versionName
    }

    signingConfigs {
        create("release") {
            if (keystorePropertiesFile.exists()) {
                keyAlias = keystoreProperties.getProperty("keyAlias")
                keyPassword = keystoreProperties.getProperty("keyPassword")
                storeFile = keystoreProperties.getProperty("storeFile")?.let { file(it) }
                storePassword = keystoreProperties.getProperty("storePassword")
            }
        }
    }

    buildTypes {
        release {
            signingConfig = if (keystorePropertiesFile.exists()) {
                signingConfigs.getByName("release")
            } else {
                signingConfigs.getByName("debug")
            }
        }
    }
}

flutter {
    source = "../.."
}

// Refuse to build a release artifact with the debug keystore unless the
// developer explicitly opts in for local testing. CI never sets this flag.
// This check runs before execution so a misconfigured release fails before
// the expensive Rust/NDK build starts.
gradle.taskGraph.whenReady {
    val releaseRequested = allTasks.any {
        it.name == "assembleRelease" || it.name == "bundleRelease"
    }
    if (!releaseRequested) return@whenReady

    if (!keystorePropertiesFile.exists() && !allowDebugRelease) {
        throw GradleException(
            "Release signing is not configured. Create mobile/android/key.properties " +
                "and add the release keystore, or pass --android-project-arg=allowDebugRelease=true " +
                "to Flutter (or -PallowDebugRelease=true to Gradle) for local testing only."
        )
    }

    if (keystorePropertiesFile.exists()) {
        val storeFilePath = keystoreProperties.getProperty("storeFile")
        val storeFile = storeFilePath?.let { file(it) }
        if (storeFile == null || !storeFile.exists()) {
            throw GradleException(
                "Release keystore file is missing: ${storeFilePath ?: "<storeFile not set in key.properties>"}"
            )
        }
    }

    if (allowDebugRelease) {
        logger.warn(
            "WARNING: allowDebugRelease=true. This release build is debug-signed and must not be published."
        )
    }
}
