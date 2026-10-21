import java.util.Properties
import groovy.json.JsonSlurper
import java.security.KeyStore

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

// Owner-provided Firebase client configuration, never a committed credential.
val googleServices = file("google-services.json")
val googleServicesSource = System.getenv("YAPPERS_GOOGLE_SERVICES_JSON")?.let(::file)
    ?: file("../../../../../../.yappers/google-services.json")
if (googleServicesSource.isFile && googleServicesSource.canonicalFile != googleServices.canonicalFile) {
    googleServicesSource.copyTo(googleServices, overwrite = true)
}
val hasFirebase = googleServices.isFile
if (hasFirebase) apply(plugin = "com.google.gms.google-services")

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
require(hubDistribution != "play" || !releaseBenchmark) { "Play builds cannot enable hubReleaseBenchmark" }

// The committed app version is the single source; isolated updater test packages
// may use Tauri's generated overlay. Never read an independent versionCode.
val appConfig = JsonSlurper().parse(file("../../../tauri.conf.json")) as Map<*, *>
val appVersion = if (providers.gradleProperty("hubUpdaterTestApplicationId").isPresent)
    tauriProperties.getProperty("tauri.android.versionName", appConfig["version"] as String)
    else appConfig["version"] as String
require(appVersion.matches(Regex("(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)"))) {
    "Android releases require a stable major.minor.patch app version"
}
val versionParts = appVersion.split('.').map { it.toLong() }
require(versionParts[0] <= 2100 && versionParts[1] < 1000 && versionParts[2] < 1000) { "Major must be at most 2100; minor and patch must be below 1000" }
val appVersionCode = versionParts[0] * 1000000 + versionParts[1] * 1000 + versionParts[2]
require(appVersionCode in 1..2100000000) { "Android versionCode must be in 1..2100000000" }

// Play uses the ignored Android root keystore.properties for its upload key;
// direct keeps ~/.yappers/android-signing.properties for its existing APK key.
// YAPPERS_ANDROID_SIGNING chooses another properties file (storeFile,
// storePassword, keyAlias, keyPassword); YAPPERS_ANDROID_* override values.
val releaseSigning = Properties().apply {
    val propFile = file(
        System.getenv("YAPPERS_ANDROID_SIGNING")
            ?: if (hubDistribution == "play") rootProject.file("keystore.properties").absolutePath
            else "${System.getProperty("user.home")}/.yappers/android-signing.properties"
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
            throw GradleException("Release signing is required. Configure the upload key in keystore.properties or YAPPERS_ANDROID_*; debug signing is never a release fallback.")
        }
    }
}

android {
    compileSdk = 36
    namespace = "io.yappers.app"
    sourceSets.getByName("main").java.srcDir("src/$hubDistribution/java")
    sourceSets.getByName("debug").manifest.srcFile("src/$hubDistribution/AndroidManifest.xml")
    sourceSets.getByName("release").manifest.srcFile("src/$hubDistribution/AndroidManifest.xml")
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = providers.gradleProperty("hubUpdaterTestApplicationId").orNull ?: "io.yappers.app"
        minSdk = 26
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        targetSdk = 36
        versionCode = appVersionCode.toInt()
        versionName = appVersion
        buildConfigField("boolean", "HUB_FCM_CONFIGURED", hasFirebase.toString())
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
            signingConfig = if (hasReleaseSigning) signingConfigs.getByName("release") else null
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

// Preflight without compiling Rust or creating a bundle. No signing secrets are logged.
val validatePlayRelease = tasks.register("validatePlayRelease") {
    doLast {
        require(hubDistribution == "play") { "This task requires the default Play channel" }
        require(!releaseBenchmark) { "Release inspection must be disabled" }
        require(android.defaultConfig.applicationId == "io.yappers.app") { "Play package must be io.yappers.app" }
        require(!providers.gradleProperty("hubUpdaterTestApplicationId").isPresent) { "Play release cannot use an updater test package override" }
        require(hasReleaseSigning) { "Missing upload signing key: configure keystore.properties or YAPPERS_ANDROID_*" }
        val keyFile = file(releaseSigning.getProperty("storeFile"))
        require(keyFile.isFile) { "Upload keystore file does not exist" }
        val store = KeyStore.getInstance(keyFile, releaseSigning.getProperty("storePassword").toCharArray())
        val alias = releaseSigning.getProperty("keyAlias")
        require(store.isKeyEntry(alias)) { "Upload alias is not a private key entry" }
        require(store.getKey(alias, releaseSigning.getProperty("keyPassword").toCharArray()) != null) { "Cannot unlock upload key" }
        require(store.getCertificate(alias).toString().contains("Android Debug").not()) { "A debug certificate cannot sign a Play upload" }
        logger.lifecycle("Play release configuration validated: io.yappers.app $appVersion ($appVersionCode), target 36, min 26")
    }
}
if (hubDistribution == "play") {
    tasks.matching { it.name.contains("Release") && it.name != "validatePlayRelease" }.configureEach {
        dependsOn(validatePlayRelease)
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation(platform("com.google.firebase:firebase-bom:34.0.0"))
    implementation("com.google.firebase:firebase-messaging:25.0.0")
    // Owner-approved offline QR decoder; core has no additional runtime dependencies.
    implementation("com.google.zxing:core:3.5.4")
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    // Owner-approved (2026-10-19): the biometric unlock of the app lock (BiometricPrompt).
    implementation("androidx.biometric:biometric:1.1.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = "tauri.build.gradle.kts")

// Instrumentation executes inside the tested app: use the same transitive versions, not older
// minimum versions from its dependencies' POMs (notably Firebase's transport-api).
afterEvaluate {
    configurations.filter { "AndroidTest" in it.name && it.name.endsWith("Classpath") }.forEach {
        val tested = configurations.findByName(it.name.replace("AndroidTest", ""))
        if (tested != null) it.shouldResolveConsistentlyWith(tested)
    }
}
