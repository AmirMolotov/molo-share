plugins {
    id("com.android.application") version "8.13.2"
    id("org.jetbrains.kotlin.android") version "2.2.21"
}

val runeAndroid = providers.gradleProperty("runeAndroid").orNull
    ?: error("Set -PruneAndroid to Rune's crates/rune/android directory, or use build-android.ps1")
val moloJni = providers.gradleProperty("moloJni").orNull ?: "../../target/android-jni"

android {
    namespace = "app.moloshare"
    compileSdk = 36
    defaultConfig {
        applicationId = "app.moloshare"
        minSdk = 26
        targetSdk = 35
        versionCode = 26
        versionName = "0.2.21"
    }
    sourceSets.getByName("main").java.srcDir(file("$runeAndroid/src/main/java"))
    sourceSets.getByName("main").jniLibs.srcDir(file(moloJni))
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    implementation("com.google.zxing:core:3.5.4")
}
