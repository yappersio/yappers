package io.yappers.app

import org.junit.Assert.*
import org.junit.Test

class AppLinkPolicyTest {
    /** M8: only a share link with a code opens the app; the site's pages stay in the browser. */
    @Test fun onlyAShareLinkWithACodeOpensTheApp() {
        assertTrue(AppLinkPolicy.opensInApp("https://yapp.contact/#hubfriend1:abc"))
        assertTrue(AppLinkPolicy.opensInApp("HTTPS://YAPP.CONTACT/#ABCDEFGHJK"))
        assertFalse(AppLinkPolicy.opensInApp("https://yapp.contact/"))
        assertFalse(AppLinkPolicy.opensInApp("https://yapp.contact/#"))
        assertFalse(AppLinkPolicy.opensInApp("https://yapp.contact/tr/#ABCDEFGHJK"))
        assertFalse(AppLinkPolicy.opensInApp("https://yapp.contact.evil/#ABCDEFGHJK"))
        assertFalse(AppLinkPolicy.opensInApp("https://yapp.contact/download"))
    }
}
