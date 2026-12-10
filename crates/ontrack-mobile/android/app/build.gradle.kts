plugins {
    id("com.android.application")
    // See the root build file: the MCP SDK requires the Kotlin
    // 2.4.21 compiler; AGP's built-in 2.2.0 cannot read its
    // metadata. Built-in Kotlin is disabled in gradle.properties.
    id("org.jetbrains.kotlin.android")
}

android {
    namespace   = "ai.qompass.ontrack"
    compileSdk  = 36
    buildToolsVersion = "37.0.0"
    ndkVersion = "30.0.16248370"

    val ndkHomeEnv: String? = System.getenv("ANDROID_NDK_HOME")
    if (ndkHomeEnv != null) {
        ndkPath = ndkHomeEnv
    }

    defaultConfig {
        applicationId = "ai.qompass.ontrack"
        minSdk        = 26
        targetSdk     = 36
        versionCode   = 201
        versionName   = "2.0.0"

        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a")
        }
    }

    // MCP QA flavor (D-118): the `mcpQa` flavor carries the Kotlin
    // MCP SDK bridge + QA activity (src/mcpQa) and links the Rust
    // cdylib built with ontrack-mobile's `mcp` cargo feature. The
    // default `store` flavor — the artifact that ships — contains
    // no MCP code, no MCP dependencies, and no MCP permissions
    // beyond what main already declares.
    flavorDimensions += "channel"
    productFlavors {
        create("store") {
            dimension = "channel"
            isDefault = true
        }
        create("mcpQa") {
            dimension = "channel"
            applicationIdSuffix = ".mcpqa"
            versionNameSuffix = "-mcpqa"
            // QA also runs on x86_64 emulators; the store flavor
            // keeps defaultConfig's ARM-only filter untouched.
            ndk {
                abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
            }
        }
    }

    signingConfigs {
        create("release") {
            val ks = System.getenv("ONTRACK_KEYSTORE")
                ?: (project.findProperty("ONTRACK_KEYSTORE") as String?)
            if (ks != null) {
                storeFile     = file(ks)
                storePassword = System.getenv("ONTRACK_KEYSTORE_PASS")
                    ?: project.findProperty("ONTRACK_KEYSTORE_PASS") as String?
                keyAlias      = System.getenv("ONTRACK_KEY_ALIAS")
                    ?: project.findProperty("ONTRACK_KEY_ALIAS") as String?
                keyPassword   = System.getenv("ONTRACK_KEY_PASS")
                    ?: project.findProperty("ONTRACK_KEY_PASS") as String?
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled     = false
            isShrinkResources   = false
            if (System.getenv("ONTRACK_KEYSTORE") != null
                || project.findProperty("ONTRACK_KEYSTORE") != null) {
                signingConfig = signingConfigs.getByName("release")
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
        debug {
            isMinifyEnabled = false
        }
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    bundle {
        abi { enableSplit = true }
        language { enableSplit = false }
        density { enableSplit = false }
    }
}

// The app pins Java 17 in compileOptions; the Kotlin compiler
// would otherwise target the host JDK. Keep both at 17.
kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

dependencies {
    // Kotlin MCP SDK (D-118) — mcpQa flavor ONLY. Versions verified
    // against Maven Central at build start (2026-10-27): kotlin-sdk
    // 0.16.0 is the latest release; Ktor 3.5.2 / coroutines 1.11.0
    // are the SDK's own build stack (its gradle/libs.versions.toml),
    // pinned here so the bridge compiles against exactly what the
    // SDK was built with. Licenses: kotlin-sdk MIT; Ktor Apache-2.0;
    // kotlinx-coroutines Apache-2.0.
    "mcpQaImplementation"("io.modelcontextprotocol:kotlin-sdk-client:0.16.0")
    "mcpQaImplementation"("io.ktor:ktor-client-okhttp:3.5.2")
    "mcpQaImplementation"("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")
}
