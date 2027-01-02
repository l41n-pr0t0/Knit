package io.github.l41n_pr0t0.klink

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PresentTest {
    @Test
    fun slidesLine() {
        assertEquals(
            SlidePlace(2, 9, 3, false, "Why \"Knit\"", "Smile\nthen wait"),
            parseSlides("slides dev 2 9 3 show [\"Why \\\"Knit\\\"\",\"Smile\\nthen wait\"]"),
        )
        assertEquals(true, parseSlides("slides dev 4 4 0 pages [\"\",\"\"]")?.pages)
        assertNull(parseSlides("slides dev 2"))
        assertNull(parseSlides("slide-picture dev 2 \"/x.png\""))
    }
}
