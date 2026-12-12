import javax.inject.Inject

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
}

/** The Rust workspace this project lives in. */
val repoRoot: File = rootProject.projectDir.parentFile

/**
 * Builds `tsundoku-ffi` for each Android ABI with cargo-ndk, into a jniLibs tree.
 * Cargo decides what needs rebuilding, so this task always runs.
 */
abstract class CargoNdkBuild : DefaultTask() {
    @get:OutputDirectory abstract val outputDir: DirectoryProperty
    @get:Input abstract val abis: ListProperty<String>
    @get:Input abstract val profile: Property<String>
    @get:Input abstract val minSdk: Property<Int>
    @get:Internal abstract val workspace: DirectoryProperty
    @get:Inject abstract val exec: ExecOperations

    @TaskAction
    fun build() {
        exec.exec {
            workingDir(workspace)
            commandLine(
                buildList {
                    addAll(listOf("cargo", "ndk"))
                    abis.get().forEach { addAll(listOf("-t", it)) }
                    addAll(listOf("--platform", minSdk.get().toString()))
                    addAll(listOf("-o", outputDir.get().asFile.absolutePath))
                    addAll(listOf("build", "-p", "tsundoku-ffi", "--profile", profile.get()))
                },
            )
        }
    }
}

/**
 * Generates the Kotlin bindings from a host build of `tsundoku-ffi` (the
 * interface is the same on every platform).
 */
abstract class UniffiBindings : DefaultTask() {
    @get:OutputDirectory abstract val outputDir: DirectoryProperty
    @get:Internal abstract val workspace: DirectoryProperty
    @get:Inject abstract val exec: ExecOperations

    @TaskAction
    fun generate() {
        val root = workspace.get().asFile
        exec.exec {
            workingDir(root)
            commandLine("cargo", "build", "-q", "-p", "tsundoku-ffi", "--features", "bindgen")
        }
        val out = outputDir.get().asFile
        out.deleteRecursively()
        exec.exec {
            workingDir(root)
            commandLine(
                root.resolve("target/debug/uniffi-bindgen").absolutePath,
                "generate",
                "--library", root.resolve("target/debug/libtsundoku_ffi.so").absolutePath,
                "--language", "kotlin",
                "--no-format",
                "--out-dir", out.absolutePath,
            )
        }
    }
}

val cargoNdkBuild = tasks.register<CargoNdkBuild>("cargoNdkBuild") {
    workspace.set(repoRoot)
    abis.set(providers.gradleProperty("rustAbis").map { it.split(",").map(String::trim) })
    profile.set(providers.gradleProperty("rustProfile"))
    minSdk.set(33)
    outputDir.set(layout.buildDirectory.dir("rust/jniLibs"))
    outputs.upToDateWhen { false }
}

val uniffiBindings = tasks.register<UniffiBindings>("uniffiBindings") {
    workspace.set(repoRoot)
    outputDir.set(layout.buildDirectory.dir("generated/uniffi"))
    outputs.upToDateWhen { false }
}

/** The workspace version (root Cargo.toml), so the app and the crates are versioned together. */
val workspaceVersion: String = providers
    .fileContents(objects.fileProperty().fileValue(repoRoot.resolve("Cargo.toml")))
    .asText.get()
    .let { Regex("""(?m)^version = "([^"]+)"""").find(it)?.groupValues?.get(1) }
    ?: error("No version in Cargo.toml")

/** 1.3.0 → 1003000: increases with every release, as Android requires. */
val workspaceVersionCode: Int = workspaceVersion.substringBefore('-').split('.')
    .map(String::toInt)
    .let { (major, minor, patch) -> major * 1_000_000 + minor * 1_000 + patch }

/**
 * Release signing, from environment variables (CI) or Gradle properties (~/.gradle/gradle.properties).
 * Without a keystore the release APK is built unsigned.
 */
fun signingValue(name: String): String? =
    providers.environmentVariable(name).orElse(providers.gradleProperty(name)).orNull?.takeIf(String::isNotBlank)

val releaseKeystore: String? = signingValue("TSUNDOKU_KEYSTORE")

android {
    namespace = "nz.tsundoku.app"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }
    ndkVersion = "30.0.14904198"

    defaultConfig {
        applicationId = "nz.tsundoku.app"
        minSdk = 33
        targetSdk = 36
        versionCode = workspaceVersionCode
        versionName = workspaceVersion
        // Only the ABIs the Rust library is built for (JNA brings many more).
        ndk {
            abiFilters += providers.gradleProperty("rustAbis").get().split(",").map(String::trim)
        }
    }

    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                storeFile = file(releaseKeystore)
                storePassword = signingValue("TSUNDOKU_KEYSTORE_PASSWORD")
                keyAlias = signingValue("TSUNDOKU_KEY_ALIAS")
                keyPassword = signingValue("TSUNDOKU_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            signingConfig = signingConfigs.findByName("release")
            // The APK is mostly the Rust library; shrinking the Kotlin side would save little
            // and risks removing what JNA and JNI reach by reflection.
            isMinifyEnabled = false
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
    }

    packaging {
        jniLibs {
            // JNA loads the library by name from the APK's lib folder.
            useLegacyPackaging = true
        }
    }
}

androidComponents {
    onVariants { variant ->
        variant.sources.jniLibs?.addGeneratedSourceDirectory(cargoNdkBuild, CargoNdkBuild::outputDir)
        variant.sources.kotlin?.addGeneratedSourceDirectory(uniffiBindings, UniffiBindings::outputDir)
    }
}

dependencies {
    // Matches the crate cargo resolved: its maven folder holds exactly one version.
    implementation("rustls:rustls-platform-verifier:latest.release")
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.process)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.webkit)
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.ui.tooling.preview)
    implementation(libs.compose.material3)
    implementation(libs.compose.material3.adaptive.navigation.suite)
    implementation(libs.compose.material.icons.extended)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.kotlinx.serialization.json)
    implementation("${libs.jna.get()}@aar")
    implementation(libs.zxing.android.embedded)
    debugImplementation(libs.compose.ui.tooling)
}
