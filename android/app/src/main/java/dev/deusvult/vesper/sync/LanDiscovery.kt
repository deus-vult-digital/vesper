package dev.deusvult.vesper.sync

import android.content.Context
import android.net.wifi.WifiManager
import dev.deusvult.vesper.model.DiscoveredHub
import dev.deusvult.vesper.model.VesperJson
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress
import java.net.NetworkInterface
import java.net.SocketTimeoutException

/**
 * Discovers Vesper Hubs on Home Wi-Fi via the same UDP beacon on port 8481 used by Linux Spokes.
 */
object LanDiscovery {
    const val DISCOVERY_UDP_PORT = 8481

    fun discoverLanHubs(context: Context, timeoutMs: Int = 1500): List<DiscoveredHub> {
        val wifi = context.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
        val lock = wifi?.createMulticastLock("vesper-lan-discovery")?.apply {
            setReferenceCounted(false)
            runCatching { acquire() }
        }
        val found = linkedMapOf<String, DiscoveredHub>()
        try {
            DatagramSocket().use { socket ->
                socket.broadcast = true
                socket.soTimeout = 350
                val payload = """{"vesper_discover":true}""".toByteArray(Charsets.UTF_8)
                val broadcastTargets = mutableSetOf(InetAddress.getByName("255.255.255.255"))
                runCatching {
                    val ifaces = NetworkInterface.getNetworkInterfaces()
                    while (ifaces != null && ifaces.hasMoreElements()) {
                        val iface = ifaces.nextElement()
                        if (!iface.isUp || iface.isLoopback) continue
                        for (ia in iface.interfaceAddresses) {
                            val bcast = ia.broadcast
                            if (bcast is Inet4Address) {
                                broadcastTargets.add(bcast)
                            }
                        }
                    }
                }
                for (target in broadcastTargets) {
                    runCatching {
                        socket.send(DatagramPacket(payload, payload.size, target, DISCOVERY_UDP_PORT))
                    }
                }

                val deadline = System.currentTimeMillis() + timeoutMs
                val buf = ByteArray(1024)
                while (System.currentTimeMillis() < deadline) {
                    try {
                        val packet = DatagramPacket(buf, buf.size)
                        socket.receive(packet)
                        val text = String(packet.data, 0, packet.length, Charsets.UTF_8)
                        val obj = VesperJson.parseToJsonElement(text).jsonObject
                        val isHub = obj["vesper_hub"]?.jsonPrimitive?.booleanOrNull == true
                        val hubUrl = obj["hub_url"]?.jsonPrimitive?.content?.trim()?.trimEnd('/')
                        val devName = obj["device_name"]?.jsonPrimitive?.content?.trim().orEmpty()
                            .ifEmpty { "Vesper Hub" }
                        if (isHub && !hubUrl.isNullOrBlank()) {
                            found[hubUrl] = DiscoveredHub(
                                deviceName = devName,
                                hubUrl = hubUrl,
                                transport = "lan",
                            )
                        }
                    } catch (_: SocketTimeoutException) {
                        // continue until overall deadline
                    } catch (_: Exception) {
                        // ignore malformed packets
                    }
                }
            }
        } catch (_: Exception) {
            // network unavailable
        } finally {
            runCatching { if (lock?.isHeld == true) lock.release() }
        }
        return found.values.toList()
    }

    fun localLanIpv4(): String? {
        return runCatching {
            val ifaces = NetworkInterface.getNetworkInterfaces()
            while (ifaces != null && ifaces.hasMoreElements()) {
                val iface = ifaces.nextElement()
                if (!iface.isUp || iface.isLoopback) continue
                val addrs = iface.inetAddresses
                while (addrs.hasMoreElements()) {
                    val addr = addrs.nextElement()
                    if (addr is Inet4Address && addr.isSiteLocalAddress) {
                        return@runCatching addr.hostAddress
                    }
                }
            }
            null
        }.getOrNull()
    }
}
