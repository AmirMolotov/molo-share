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
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
            capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) {
            manager.getLinkProperties(network)?.let { network to it }
        } else null
    }
}

internal fun localShareAddress(context: Context): String? =
    localNetworks(context).firstNotNullOfOrNull { (_, properties) ->
        properties.linkAddresses.firstOrNull {
            val address = it.address
            address is Inet4Address && (address.isSiteLocalAddress || address.isLinkLocalAddress)
        }?.address?.hostAddress
    }

internal fun routeToPeer(context: Context, url: URL): Network? {
    val parts = url.host.split('.')
    if (parts.size != 4) return null
    val bytes = parts.map { it.toIntOrNull()?.takeIf { value -> value in 0..255 }?.toByte() ?: return null }
    val host = InetAddress.getByAddress(bytes.toByteArray())
    return localNetworks(context).firstOrNull { (_, properties) ->
        properties.routes.any { it.destination.prefixLength > 0 && it.matches(host) }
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
    action: (HttpURLConnection) -> T,
): T {
    val endpoint = URL(url)
    val preferred = routeToPeer(this, endpoint)
    val connection = if (retryReadConnection) {
        try {
            val first = openHttp(endpoint, preferred, headers)
            try {
                if (first.responseCode == -1) throw IOException("No HTTP response")
                first
            } catch (error: IOException) {
                first.disconnect()
                throw error
            }
        } catch (error: IOException) {
            val alternate = if (preferred != null) null else localNetworks(this).firstOrNull()?.first ?: throw error
            openHttp(endpoint, alternate, headers)
        }
    } else {
        openHttp(endpoint, preferred, headers)
    }
    return try { action(connection) } finally { connection.disconnect() }
}

internal fun <T> Context.useUploadHttp(
    url: String,
    action: (HttpURLConnection) -> T,
): T {
    val endpoint = URL(url)
    val probe = URL(endpoint, "library")
    val candidates = (listOf(routeToPeer(this, endpoint), null) + localNetworks(this).map { it.first }).distinct()
    var lastFailure: IOException? = null
    for (network in candidates) {
        val check = openHttp(probe, network)
        try {
            check.checkStatus()
        } catch (error: ShareStatusException) {
            throw error
        } catch (error: IOException) {
            lastFailure = error
            continue
        } finally {
            check.disconnect()
        }
        val connection = openHttp(endpoint, network)
        try {
            connection.requestMethod = "POST"
            connection.doOutput = true
            connection.setRequestProperty("Content-Type", "application/octet-stream")
            connection.readTimeout = 60_000
            // Some document providers report an estimate or a stale size.
            connection.setChunkedStreamingMode(64 * 1024)
            return action(connection)
        } finally {
            connection.disconnect()
        }
    }
    throw UploadRouteException(lastFailure)
}

internal class UploadRouteException(cause: IOException?) : IOException("No working route to the share", cause)
