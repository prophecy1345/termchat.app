package app.termchat

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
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
import java.net.NetworkInterface

/** The only thing the local network hears (ADR-091): that an app of this name is here. */
private const val TYPE = "_termchat._tcp"

/** Announcements waiting to be looked up, and how long one lookup may take. */
private const val MAX_WAITING = 64
private const val RESOLVE_MS = 10_000L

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
    private val connectivity = context.getSystemService(ConnectivityManager::class.java)
    private var running = false
    /** Android resolves one announcement at a time. */
    private val waiting = ArrayDeque<NsdServiceInfo>()
    private var resolving: NsdManager.ResolveListener? = null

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
        giveUp()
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
        override fun onServiceFound(info: NsdServiceInfo) = later {
            if (waiting.size < MAX_WAITING) waiting.addLast(info)
            next()
        }
        override fun onServiceLost(info: NsdServiceInfo) = later {
            waiting.removeAll { it.serviceName == info.serviceName }
            account.nearbyGone(info.serviceName)
        }
        override fun onDiscoveryStarted(type: String) {}
        override fun onDiscoveryStopped(type: String) {}
        override fun onStartDiscoveryFailed(type: String, error: Int) {}
        override fun onStopDiscoveryFailed(type: String, error: Int) {}
    }

    /** Android calls back on threads of its own; after a stop nothing counts. */
    private fun later(go: () -> Unit) { main.post { if (running) go() } }

    private fun next() {
        if (resolving != null) return
        val info = waiting.removeFirstOrNull() ?: return
        val listener = object : NsdManager.ResolveListener {
            override fun onServiceResolved(found: NsdServiceInfo) = done { tell(found) }
            override fun onResolveFailed(info: NsdServiceInfo, error: Int) = done {}
            private fun done(go: () -> Unit) {
                main.post {
                    // Late, after the time was up or a stop: another one may run.
                    if (resolving !== this) return@post
                    resolving = null
                    go()
                    next()
                }
            }
        }
        resolving = listener
        // Android sets no end to it: a phone that left would stop the search.
        main.postDelayed({ if (resolving === listener) { giveUp(); next() } }, RESOLVE_MS)
        // The newer call that follows changes needs Android 14; a phone that
        // moves is announced again.
        @Suppress("DEPRECATION")
        nsd.resolveService(info, listener)
    }

    private fun giveUp() {
        val listener = resolving ?: return
        resolving = null
        if (Build.VERSION.SDK_INT >= 34) runCatching { nsd.stopServiceResolution(listener) }
    }

    private fun tell(found: NsdServiceInfo) {
        @Suppress("DEPRECATION")
        val hosts = if (Build.VERSION.SDK_INT >= 34) found.hostAddresses else listOfNotNull(found.host)
        val named = if (Build.VERSION.SDK_INT >= 33) found.network else null
        // The engine listens on IPv4 only.
        for (host in hosts.filterIsInstance<Inet4Address>().take(4)) {
            val network = named ?: wifiWith(host)
            // On neither: only a guest of our own hotspot goes without a network.
            if (network == null && !onHotspot(host)) continue
            val addr = host.hostAddress ?: continue
            account.nearbyFound(found.serviceName, listOf(addr), found.port.toUShort(), network?.networkHandle?.toULong(), binder)
            return
        }
    }

    /** The Wi-Fi whose own addresses include [host]. */
    @Suppress("DEPRECATION")
    private fun wifiWith(host: Inet4Address): Network? = connectivity.allNetworks.firstOrNull { n ->
        val caps = connectivity.getNetworkCapabilities(n)
        caps != null && caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) &&
            !caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) &&
            connectivity.getLinkProperties(n)?.linkAddresses.orEmpty().any { near(it.address, it.prefixLength, host) }
    }

    /** [host] is on an interface of ours that belongs to no network: the hotspot. */
    @Suppress("DEPRECATION")
    private fun onHotspot(host: Inet4Address): Boolean {
        val networks = connectivity.allNetworks.mapNotNull { connectivity.getLinkProperties(it)?.interfaceName }
        return runCatching {
            NetworkInterface.getNetworkInterfaces().asSequence()
                .filter { it.isUp && !it.isLoopback && it.name !in networks }
                .any { i -> i.interfaceAddresses.any { near(it.address, it.networkPrefixLength.toInt(), host) } }
        }.getOrDefault(false)
    }

    private fun near(ours: java.net.InetAddress, prefix: Int, host: Inet4Address): Boolean {
        if (ours !is Inet4Address || prefix !in 1..32) return false
        fun bits(a: Inet4Address) = a.address.fold(0) { n, b -> (n shl 8) or (b.toInt() and 0xff) }
        return (bits(ours) xor bits(host)) ushr (32 - prefix) == 0
    }

    /** On a Wi-Fi with no internet Android would call the phone over mobile data. */
    private val binder = object : SocketBinder {
        // Network.fromNetworkHandle needs Android 9.
        @Suppress("DEPRECATION")
        override fun bind(network: ULong, socket: Int) = runCatching {
            val wifi = connectivity.allNetworks.first { it.networkHandle.toULong() == network }
            // A copy of the descriptor for the same socket: closing it leaves the engine's open.
            ParcelFileDescriptor.fromFd(socket).use { wifi.bindSocket(it.fileDescriptor) }
        }.isSuccess
    }

    companion object {
        /** What Android asks the user before an app may use the local network; before 17 nothing. */
        val permission = if (Build.VERSION.SDK_INT >= 37) Manifest.permission.ACCESS_LOCAL_NETWORK else null

        fun allowed(context: Context) =
            permission == null || context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED
    }
}
