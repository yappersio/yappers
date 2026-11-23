package io.yappers.app

import android.content.Context
import android.content.res.Configuration
import java.util.Locale

/**
 * The languages the native notification, voice and background surfaces ship, and the Android
 * locale tag each one uses. The webview sends its resolved UI language; a language with one
 * catalog accepts any region (`de-AT` -> `de`), and every Portuguese tag uses `pt-BR`.
 */
object NativeLocale {
  private val supported = setOf("en", "tr", "de", "es", "fr", "pt-BR")

  fun resolve(value: String?): String? {
    val tag = value?.trim()?.replace('_', '-') ?: return null
    if (tag in supported) return tag
    return when (tag.substringBefore('-').lowercase(Locale.ROOT)) {
      "en", "tr", "de", "es", "fr" -> tag.substringBefore('-').lowercase(Locale.ROOT)
      "pt" -> "pt-BR"
      else -> null
    }
  }

  /** This context with the supported locale [value], else the context itself. */
  fun context(context: Context, value: String?): Context {
    val tag = resolve(value) ?: return context
    return context.createConfigurationContext(
      Configuration(context.resources.configuration).apply { setLocale(Locale.forLanguageTag(tag)) }
    )
  }
}
