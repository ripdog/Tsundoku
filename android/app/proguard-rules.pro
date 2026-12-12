# rustls-platform-verifier's Kotlin half is only called from Rust over JNI.
-keep, includedescriptorclasses class org.rustls.platformverifier.** { *; }
# Called from Rust (JNI) and through JNA.
-keep class nz.tsundoku.app.Tls { *; }
-keep class com.sun.jna.** { *; }
-keep class uniffi.** { *; }
