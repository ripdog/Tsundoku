package nz.tsundoku.app

import android.app.Application

/** Starts the Rust core as soon as the process does, so jobs resume promptly, and the app lock. */
class TsundokuApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        Tls.init(this)
        Backend.start(this)
        AppLock.init(this)
    }
}
