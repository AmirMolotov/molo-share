package app.moloshare

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import java.io.IOException
import java.net.HttpURLConnection
import java.net.Inet4Address
import java.net.InetAddress
import java.net.Proxy
import java.net.URL

@Suppress("DEPRECATION")
private fun localNetworks(context: Context): List<Pair<Network, LinkProperties>> {
    val manager = context.getSystemService(ConnectivityManager::class.java) ?: return emptyList()
    return manager.allNetworks.mapNotNull { network ->
        val capabilities = manager.getNetworkCapabilities(network) ?: return@mapNotNull null
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN) &&
            (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
                capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET))) {
            manager.getLinkProperties(network)?.let { network to it }
        } else null
    }.sortedByDescending { (network, _) -> network == manager.activeNetwork }
}

internal fun localShareAddress(context: Context): String? {
    val candidates = localNetworks(context).flatMap { (_, properties) ->
        val hasGateway = properties.routes.any { it.isDefaultRoute && it.gateway is Inet4Address }
        properties.linkAddresses.mapNotNull { link ->
            val address = link.address as? Inet4Address ?: return@mapNotNull null
            if (!address.isSiteLocalAddress && !address.isLinkLocalAddress) return@mapNotNull null
            val onLink = properties.routes.any {
                !it.hasGateway() && it.destination.prefixLength in 1..31 && it.matches(address)
            }
            if (!onLink) return@mapNotNull null
            // A routed LAN is more useful than an auxiliary local-only Wi-Fi link.
            val priority = when {
                address.isLinkLocalAddress -> 0
                hasGateway -> 2
                else -> 1
            }
            address to priority
        }
    }
    return candidates.maxByOrNull { it.second }?.first?.hostAddress
}

internal fun routeToPeer(context: Context, url: URL): Network? {
    val parts = url.host.split('.')
    if (parts.size != 4) return null
    val bytes = parts.map { it.toIntOrNull()?.takeIf { value -> value in 0..255 }?.toByte() ?: return null }
    val host = InetAddress.getByAddress(bytes.toByteArray())
    if (!host.isSiteLocalAddress && !host.isLinkLocalAddress) return null
    val networks = localNetworks(context)
    return networks.firstOrNull { (_, properties) ->
        properties.routes.any { it.destination.prefixLength > 0 && it.matches(host) }
    }?.first ?: networks.firstOrNull { (_, properties) ->
        if (host.isLinkLocalAddress) return@firstOrNull false
        properties.routes.any { it.isDefaultRoute && it.gateway is Inet4Address }
    }?.first
}

private fun openHttp(endpoint: URL, network: Network?, headers: Map<String, String> = emptyMap()): HttpURLConnection {
    val connection = (network?.openConnection(endpoint, Proxy.NO_PROXY) ?: endpoint.openConnection(Proxy.NO_PROXY)) as HttpURLConnection
    connection.instanceFollowRedirects = false
    connection.connectTimeout = 4000
    connection.readTimeout = 15000
    headers.forEach { (name, value) -> connection.setRequestProperty(name, value) }
    return connection
}

internal fun <T> Context.useHttp(
    url: String,
    retryReadConnection: Boolean = false,
    headers: Map<String, String> = emptyMap(),
    prepare: (HttpURLConnection) -> Unit = {},
    action: (HttpURLConnection) -> T,
): T {
    val endpoint = URL(url)
    val preferred = routeToPeer(this, endpoint)
    val connection = if (retryReadConnection) {
        fun openResponding(network: Network?): HttpURLConnection {
            val candidate = openHttp(endpoint, network, headers)
            try {
                prepare(candidate)
                if (candidate.responseCode == -1) throw IOException("No HTTP response")
                return candidate
            } catch (error: Exception) {
                candidate.disconnect()
                throw error
            }
        }
        try {
            openResponding(preferred)
        } catch (error: Exception) {
            if (error !is IOException && error !is SecurityException) throw error
            val alternate = if (preferred != null) null else localNetworks(this).firstOrNull()?.first ?: throw error
            openResponding(alternate)
        }
    } else {
        openHttp(endpoint, preferred, headers)
    }
    return try {
        if (!retryReadConnection) prepare(connection)
        action(connection)
    } finally { connection.disconnect() }
}

internal fun <T> Context.usePartyHttp(
    url: String,
    library: String,
    headers: Map<String, String>,
    prepare: (HttpURLConnection) -> Unit = {},
    action: (HttpURLConnection) -> T,
): T {
    val endpoint = URL(url)
    val probe = URL(library)
    val candidates = (listOf(routeToPeer(this, endpoint), null) + localNetworks(this).map { it.first }).distinct()
    var lastFailure: Exception? = null
    for (network in candidates) {
        try {
            val check = openHttp(probe, network)
            try {
                check.readTimeout = 5000
                check.checkStatus()
            } finally {
                check.disconnect()
            }
        } catch (error: ShareStatusException) {
            throw error
        } catch (error: Exception) {
            if (error !is IOException && error !is SecurityException) throw error
            lastFailure = error
            continue
        }
        val connection = openHttp(endpoint, network, headers)
        try {
            prepare(connection)
            return action(connection)
        } finally {
            connection.disconnect()
        }
    }
    if (lastFailure is SecurityException) throw lastFailure
    throw PartyRouteException(lastFailure)
}

internal class PartyRouteException(cause: Exception?) : IOException("No working route to the party", cause)
