package io.yappers.app

/** Which App Links this app opens, kept testable on the JVM. */
object AppLinkPolicy {
    /** The web layer's own share-link form (`parseOpenIntent.ts`): `https://yapp.contact/#<code>`. */
    private val SHARE_LINK = Regex("^https://yapp\\.contact/#.", RegexOption.IGNORE_CASE)

    /**
     * Whether a verified `yapp.contact` link is a share link the app opens. The site's own pages,
     * which the intent filter cannot tell apart by their fragment, go to the browser (M8).
     */
    fun opensInApp(url: String): Boolean = SHARE_LINK.containsMatchIn(url)
}
