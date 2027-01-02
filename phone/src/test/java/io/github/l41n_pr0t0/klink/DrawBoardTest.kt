package io.github.l41n_pr0t0.klink

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test

class DrawBoardTest {
    @Test
    fun aPageSaysWhatIsUnderItsInk() = runBlocking {
        val got = mutableListOf<Pair<String, String>>()
        val job = launch(Dispatchers.Unconfined, CoroutineStart.UNDISPATCHED) { Board.background.collect { got += it } }
        Board.onLine("draw-page abc 1 2 white")
        Board.onLine("draw-page abc 2 2 black grid")
        assertEquals(2 to 2, Board.page.value)
        // An older computer sends only the numbers.
        Board.onLine("draw-page abc 1 3")
        assertEquals(1 to 3, Board.page.value)
        assertEquals(listOf("white" to "plain", "black" to "grid"), got)
        job.cancel()
    }

    @Test
    fun anOlderComputerHasOnlyThePen() {
        Board.reset()
        Board.onLine("draw-page abc 1 1 white")
        assertEquals(false, Board.rich.value)
        Board.onLine("""draw-board abc 2 -10 5.5 0.5 320 0 "My map"""")
        assertEquals(true, Board.rich.value)
        assertEquals(Cam(0.5f, 320f, 0f), Board.pad.value)
        Board.onLine("""draw-view abc 1800 7 2 -10 5.5 "/data/a b.png"""")
        Board.onLine("""draw-view abc 1700 6 1 0 0 "/data/late.png"""")
        assertEquals("/data/a b.png" to 7, Board.view.value?.let { it.path to it.strokes })
        assertEquals(Cam(2f, -10f, 5.5f), Board.view.value?.cam)
        Board.onLine("""draw-drawings abc [{"id":"17","name":"","changed":5,"pages":3,"thumb":""}]""")
        assertEquals(listOf("17" to 3), Board.drawings.value?.map { it.id to it.pages })
        Board.reset()
    }
}
