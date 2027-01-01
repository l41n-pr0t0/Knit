package io.github.l41n_pr0t0.klink

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SendTest {
    @Test
    fun aLinkSharedWithItsTitleIsALink() {
        val url = "https://kde.org/a?b=c"
        for (t in listOf(url, "An article $url", "An article\n$url\n", "$url\nAn article")) assertEquals(t, url, Send.link(t))
        for (t in listOf("no link", "$url and $url/2", "read $url before noon", "x".repeat(201) + " $url")) assertNull(t, Send.link(t))
    }
}
