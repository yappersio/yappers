package io.yappers.app

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import org.json.JSONObject

/**
 * Only transport/cost facts leave native code, never addresses or network identifiers. `changed`
 * tells the webview of a new kind or cost; `routed` tells Rust of a new default network or new
 * addresses on it, so its endpoints read their interfaces again (iroh sees no route change here).
 */
internal class AndroidNetworkMonitor(context: Context, private val changed: () -> Unit, private val routed: () -> Unit) {
  private val manager = context.getSystemService(ConnectivityManager::class.java)
  @Volatile private var current: Network? = null
  @Volatile var json = "{\"kind\":\"unknown\",\"metered\":true}"
    private set
  private var registered = false
  private val callback = object : ConnectivityManager.NetworkCallback() {
    override fun onAvailable(network: Network) {
      current = network
      publish(null)
      routed()
    }
    override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
      if (current == network) publish(capabilities)
    }
    override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
      if (current == network) routed()
    }
    override fun onLost(network: Network) {
      if (current == network) { current = null; publish(null); routed() }
    }
  }
  fun start() {
    if (registered) return
    try {
      current = manager.activeNetwork
      publish(current?.let { manager.getNetworkCapabilities(it) })
      manager.registerDefaultNetworkCallback(callback)
      registered = true
    } catch (_: SecurityException) { current = null; publish(null) }
  }
  private fun publish(capabilities: NetworkCapabilities?) {
    val kind = when {
      current == null -> "offline"
      capabilities == null -> "unknown"
      capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "cellular"
      capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
      else -> "other"
    }
    val next = JSONObject().put("kind", kind)
      .put("metered", capabilities?.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) != true).toString()
    if (next != json) { json = next; changed() }
  }
  fun close() {
    if (registered) { manager.unregisterNetworkCallback(callback); registered = false }
  }
}
