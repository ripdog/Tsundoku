package nz.tsundoku.app

import android.content.Context

/** HTTPS set-up the Rust core needs before its first request. */
object Tls {
    init {
        System.loadLibrary("tsundoku_ffi")
    }

    /** Lets rustls-platform-verifier check certificates with Android's trust store. */
    @JvmStatic
    external fun init(context: Context)
}
