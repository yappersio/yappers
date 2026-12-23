package io.yappers.app

/**
 * The launcher activity aliases of the app-icon lane (decision 2026-11-19):
 * one per look id plus the default. The names match AndroidManifest.xml;
 * AppIconSwitch enables exactly the chosen alias with DONT_KILL_APP.
 */
object AppIconAliases {
  const val DEFAULT = "LauncherDefault"

  /** Every alias the manifest declares; the default is the first. */
  val ALL = listOf(
    DEFAULT,
    "LauncherSkyLight",
    "LauncherSkyDark",
    "LauncherNightDark",
    "LauncherLensLight",
    "LauncherLensDark",
    "LauncherHorizonDark",
    "LauncherPixelLight",
    "LauncherPixelDark",
    "LauncherRelayDark",
    "LauncherTerminalDark",
  )

  private val BY_LOOK = mapOf(
    "sky-light" to "LauncherSkyLight",
    "sky-dark" to "LauncherSkyDark",
    "night-dark" to "LauncherNightDark",
    "lens-light" to "LauncherLensLight",
    "lens-dark" to "LauncherLensDark",
    "horizon-dark" to "LauncherHorizonDark",
    "pixel-light" to "LauncherPixelLight",
    "pixel-dark" to "LauncherPixelDark",
    "relay-dark" to "LauncherRelayDark",
    "terminal-dark" to "LauncherTerminalDark",
  )

  /** The alias for `look`; an absent or unknown look is the default icon. */
  fun aliasFor(look: String?): String = BY_LOOK[look] ?: DEFAULT

  /**
   * Which aliases to enable (true) and disable (false). The chosen one comes
   * first so the launcher always has an enabled target during the switch.
   */
  fun plan(look: String?): List<Pair<String, Boolean>> {
    val chosen = aliasFor(look)
    return listOf(chosen to true) + ALL.filter { it != chosen }.map { it to false }
  }
}
