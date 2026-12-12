package nz.tsundoku.app

import android.app.Application

/** Starts the Rust core as soon as the process does, so jobs resume promptly. */
class TsundokuApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        Tls.init(this)
        Backend.start(this)
    }
}
