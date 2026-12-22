package app.termchat

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.Network
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import app.termchat.engine.Account
import app.termchat.engine.SocketBinder
import java.net.Inet4Address

/** The only thing the local network hears (ADR-091): that an app of this name is here. */
private const val TYPE = "_termchat._tcp"

/**
 * ADR-091: announces this phone on the local network and looks for others.
 * The engine does the rest: who they are, and what they get. Runs while the
 * account is open and the app is in front, or stays connected.
 */
class Nearby(context: Context, private val account: Account) {
    private val main = Handler(Looper.getMainLooper())
    private val nsd = context.getSystemService(NsdManager::class.java)
    // Without it a phone hears no announcements in the background, and before
    // Android 13 none at all.
    private val multicast = context.getSystemService(WifiManager::class.java)
        .createMulticastLock("termchat:nearby").apply { setReferenceCounted(false) }
    private var running = false
    /** Android resolves one announcement at a time. */
    private val waiting = ArrayDeque<NsdServiceInfo>()
    private var resolving = false

    fun start() {
        val service = account.nearbyStart()
        running = true
        multicast.acquire()
        val info = NsdServiceInfo().apply {
            serviceName = service.name
            serviceType = TYPE
            port = service.port.toInt()
        }
        nsd.registerService(info, NsdManager.PROTOCOL_DNS_SD, announced)
        nsd.discoverServices(TYPE, NsdManager.PROTOCOL_DNS_SD, seen)
    }

    fun stop() {
        if (!running) return
        running = false
        waiting.clear()
        // Either may have failed to start; Android throws for those.
        runCatching { nsd.unregisterService(announced) }
        runCatching { nsd.stopServiceDiscovery(seen) }
        multicast.release()
        account.nearbyStop()
    }

    private val announced = object : NsdManager.RegistrationListener {
        override fun onServiceRegistered(info: NsdServiceInfo) {}
        override fun onRegistrationFailed(info: NsdServiceInfo, error: Int) {}
        override fun onServiceUnregistered(info: NsdServiceInfo) {}
        override fun onUnregistrationFailed(info: NsdServiceInfo, error: Int) {}
    }

    private val seen = object : NsdManager.DiscoveryListener {
        override fun onServiceFound(info: NsdServiceInfo) = later { waiting.addLast(info); next() }
        override fun onServiceLost(info: NsdServiceInfo) = later { account.nearbyGone(info.serviceName) }
        override fun onDiscoveryStarted(type: String) {}
        override fun onDiscoveryStopped(type: String) {}
        override fun onStartDiscoveryFailed(type: String, error: Int) {}
        override fun onStopDiscoveryFailed(type: String, error: Int) {}
    }

    /** Android calls back on threads of its own; after a stop nothing counts. */
    private fun later(go: () -> Unit) { main.post { if (running) go() } }

    private fun next() {
        if (resolving) return
        val info = waiting.removeFirstOrNull() ?: return
        resolving = true
        // The newer call that follows changes needs Android 14; a phone that
        // moves is announced again.
        @Suppress("DEPRECATION")
        nsd.resolveService(info, object : NsdManager.ResolveListener {
            override fun onServiceResolved(found: NsdServiceInfo) = done { tell(found) }
            override fun onResolveFailed(info: NsdServiceInfo, error: Int) = done {}
            private fun done(go: () -> Unit) {
                main.post {
                    resolving = false
                    if (running) { go(); next() }
                }
            }
        })
    }

    private fun tell(found: NsdServiceInfo) {
        @Suppress("DEPRECATION")
        val hosts = if (Build.VERSION.SDK_INT >= 34) found.hostAddresses else listOfNotNull(found.host)
        val network = if (Build.VERSION.SDK_INT >= 33) found.network?.networkHandle?.toULong() else null
        // The engine listens on IPv4 only.
        val addrs = hosts.filterIsInstance<Inet4Address>().mapNotNull { it.hostAddress }
        account.nearbyFound(found.serviceName, addrs, found.port.toUShort(), network, Binder)
    }

    /** On a Wi-Fi with no internet Android would call the phone over mobile data. */
    private object Binder : SocketBinder {
        override fun bind(network: ULong, socket: Int) {
            // A copy of the descriptor for the same socket: closing it leaves the engine's open.
            runCatching {
                ParcelFileDescriptor.fromFd(socket).use {
                    Network.fromNetworkHandle(network.toLong()).bindSocket(it.fileDescriptor)
                }
            }
        }
    }

    companion object {
        /** What Android asks the user before an app may use the local network; before 17 nothing. */
        val permission = if (Build.VERSION.SDK_INT >= 37) Manifest.permission.ACCESS_LOCAL_NETWORK else null

        fun allowed(context: Context) =
            permission == null || context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED
    }
}
