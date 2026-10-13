import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

// Opt-in inspector for emulator measurements; the normal release keeps it disabled.
val releaseBenchmark = providers.gradleProperty("hubReleaseBenchmark").orNull == "true"
val hubDistribution = providers.gradleProperty("hubDistribution").orNull ?: "play"
require(hubDistribution in listOf("direct", "play")) { "hubDistribution must be direct or play" }

// The release key never lives in the repo. YAPPERS_ANDROID_SIGNING names a properties file
// (storeFile, storePassword, keyAlias, keyPassword), by default
// ~/.yappers/android-signing.properties; YAPPERS_ANDROID_STORE_FILE, _STORE_PASSWORD, _KEY_ALIAS
// and _KEY_PASSWORD override single values. scripts/android-create-release-key.ps1 writes both.
val releaseSigning = Properties().apply {
    val propFile = file(
        System.getenv("YAPPERS_ANDROID_SIGNING")
            ?: "${System.getProperty("user.home")}/.yappers/android-signing.properties"
    )
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
    mapOf(
        "storeFile" to "YAPPERS_ANDROID_STORE_FILE",
        "storePassword" to "YAPPERS_ANDROID_STORE_PASSWORD",
        "keyAlias" to "YAPPERS_ANDROID_KEY_ALIAS",
        "keyPassword" to "YAPPERS_ANDROID_KEY_PASSWORD",
    ).forEach { (key, variable) -> System.getenv(variable)?.let { setProperty(key, it) } }
}
val hasReleaseSigning = listOf("storeFile", "storePassword", "keyAlias", "keyPassword")
    .all { !releaseSigning.getProperty(it).isNullOrEmpty() }
if (!hasReleaseSigning) {
    gradle.taskGraph.whenReady {
        if (allTasks.any { it.name.contains("Release") }) {
            logger.warn(
                """
                |
                |*****************************************************************************
                |* NO RELEASE KEY: this release APK is signed with the DEBUG keystore.       *
                |* It cannot update a properly signed install. Testing only.                 *
                |* Set up the key with scripts/android-create-release-key.ps1.               *
                |*****************************************************************************
                """.trimMargin()
            )
        }
    }
}

android {
    compileSdk = 35
    namespace = "io.yappers.app"
    sourceSets.getByName("main").java.srcDir("src/$hubDistribution/java")
    sourceSets.getByName("debug").manifest.srcFile("src/$hubDistribution/AndroidManifest.xml")
    sourceSets.getByName("release").manifest.srcFile("src/$hubDistribution/AndroidManifest.xml")
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = providers.gradleProperty("hubUpdaterTestApplicationId").orNull ?: "io.yappers.app"
        minSdk = 26
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        targetSdk = 35
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
        buildConfigField("boolean", "HUB_RELEASE_BENCHMARK", releaseBenchmark.toString())
        buildConfigField("String", "HUB_DISTRIBUTION", "\"$hubDistribution\"")
    }
    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseSigning.getProperty("storeFile"))
                storePassword = releaseSigning.getProperty("storePassword")
                keyAlias = releaseSigning.getProperty("keyAlias")
                keyPassword = releaseSigning.getProperty("keyPassword")
            }
        }
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {
                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            // Only the explicit emulator benchmark can load the bounded local fixture server.
            manifestPlaceholders["usesCleartextTraffic"] = releaseBenchmark.toString()
            isDebuggable = false
            isJniDebuggable = false
            isProfileable = releaseBenchmark
            isMinifyEnabled = true
            // Without a release key the APK is debug-signed; the warning above says so.
            signingConfig = signingConfigs.getByName(if (hasReleaseSigning) "release" else "debug")
            proguardFiles(
                *fileTree(".") {
                    include("**/*.pro")
                    exclude("**/proguard-benchmark-tests.pro")
                }
                    .plus(getDefaultProguardFile("proguard-android-optimize.txt"))
                    .toList().toTypedArray()
            )
            if (releaseBenchmark) proguardFiles("proguard-benchmark-tests.pro")
        }
    }
    kotlinOptions {
        jvmTarget = "1.8"
    }
    buildFeatures {
        buildConfig = true
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    // Owner-approved offline QR decoder; core has no additional runtime dependencies.
    implementation("com.google.zxing:core:3.5.4")
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = "tauri.build.gradle.kts")
