package app.termchat

import android.app.Application
import android.os.Build
import android.os.Process

/** Holds the model for the whole process, so the connection service can keep it. */
class TermchatApp : Application() {
    lateinit var model: Model
        private set

    override fun onCreate() {
        super.onCreate()
        // The isolated decoder still gets an Application object; account state,
        // settings and the network stay out of it.
        // Before Android 9 by the user ids kept for isolated processes.
        if (if (Build.VERSION.SDK_INT >= 28) Process.isIsolated() else Process.myUid() % 100_000 >= 99_000) return
        // Tor bridges (ADR-015): lyrebird ships as a native library, the only
        // place Android lets an app start its own program from.
        app.termchat.engine.setTransportProgram("${applicationInfo.nativeLibraryDir}/liblyrebird.so")
        model = Model(this)
    }

}
