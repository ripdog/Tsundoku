pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
        // rustls-platform-verifier's Kotlin half ships inside its crate; cargo knows where.
        exclusiveContent {
            forRepository {
                maven {
                    url = uri(rustlsPlatformVerifierMaven())
                    metadataSources { mavenPom(); artifact() }
                }
            }
            filter { includeGroup("rustls") }
        }
    }
}

/** The `maven` folder of the rustls-platform-verifier-android crate cargo downloaded. */
fun rustlsPlatformVerifierMaven(): String {
    val metadata = providers.exec {
        workingDir = settingsDir.parentFile
        commandLine(
            "cargo", "metadata", "--format-version", "1", "--filter-platform", "aarch64-linux-android",
            "--manifest-path", "crates/tsundoku-ffi/Cargo.toml",
        )
    }.standardOutput.asText.get()
    val manifest = Regex("\"manifest_path\":\"([^\"]*rustls-platform-verifier-android-[^\"]*Cargo\\.toml)\"")
        .find(metadata)?.groupValues?.get(1)
        ?: error("cargo metadata did not list rustls-platform-verifier-android")
    return File(manifest).parentFile.resolve("maven").path
}

rootProject.name = "Tsundoku"
include(":app")
