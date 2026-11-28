package com.carriez.flutter_hbb

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.RouteInfo
import android.os.Build
import java.net.InetAddress

internal object PersonalStreamRoute {
    private const val METERED_OR_UNKNOWN = 0
    private const val UNMETERED_WAN = 1
    private const val LAN = 2

    fun classify(context: Context, local: ByteArray, remote: ByteArray): Int {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return METERED_OR_UNKNOWN
        val manager = context.getSystemService(ConnectivityManager::class.java) ?: return METERED_OR_UNKNOWN
        val network = manager.activeNetwork ?: return METERED_OR_UNKNOWN
        val capabilities = manager.getNetworkCapabilities(network) ?: return METERED_OR_UNKNOWN
        if (!capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) ||
            !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN) ||
            capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN) ||
            capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) ||
            !(capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
                capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET))
        ) return METERED_OR_UNKNOWN

        val links = manager.getLinkProperties(network) ?: return METERED_OR_UNKNOWN
        val route = if (local.isEmpty()) {
            UNMETERED_WAN
        } else {
            val source = InetAddress.getByAddress(local)
            val peer = InetAddress.getByAddress(remote)
            val matches = links.routes.filter { it.matches(peer) }
            val longest = matches.maxOfOrNull { it.destination.prefixLength } ?: 0
            // A more specific route via a gateway wins even when a wider connected subnet matches.
            val onLink = longest > 0 && links.interfaceName != null &&
                links.linkAddresses.any { it.address == source } &&
                matches.filter { it.destination.prefixLength == longest }.all {
                    it.`interface` == links.interfaceName && it.destination.contains(source) &&
                        it.gateway?.isAnyLocalAddress != false &&
                        (Build.VERSION.SDK_INT < 33 || it.type == RouteInfo.RTN_UNICAST)
                }
            if (onLink) LAN else UNMETERED_WAN
        }
        return if (manager.activeNetwork == network) route else METERED_OR_UNKNOWN
    }
}
