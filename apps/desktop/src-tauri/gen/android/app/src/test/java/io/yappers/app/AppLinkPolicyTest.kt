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

    /** A Space code's share link opens the app too; the bare Space page stays in the browser. */
    @Test fun aSpaceShareLinkWithACodeOpensTheApp() {
        assertTrue(AppLinkPolicy.opensInApp("https://yapp.contact/space#ABCDEFGHJK"))
        assertTrue(AppLinkPolicy.opensInApp("https://yapp.contact/space/#ABCDEFGHJK"))
        assertTrue(AppLinkPolicy.opensInApp("HTTPS://YAPP.CONTACT/SPACE#ABCDEFGHJK"))
        assertFalse(AppLinkPolicy.opensInApp("https://yapp.contact/space"))
        assertFalse(AppLinkPolicy.opensInApp("https://yapp.contact/space#"))
        assertFalse(AppLinkPolicy.opensInApp("https://yapp.contact/tr/space#ABCDEFGHJK"))
        assertFalse(AppLinkPolicy.opensInApp("https://yapp.contact/spaces#ABCDEFGHJK"))
    }
}
