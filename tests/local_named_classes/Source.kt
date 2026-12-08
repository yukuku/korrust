package localholders

class Token(val text: String)

fun make(number: Int, label: String?): Any {
    class Entry(val count: Int, var label: String?)
    return Entry(number, label)
}
fun second(): Any {
    class Entry(val text: String)
    return Entry("second")
}
fun empty(): Any {
    class Empty
    return Empty()
}
fun plain(value: Int): Any {
    class Plain(input: Int)
    return Plain(value)
}
fun localShadow(): Int {
    class Token(val count: Int)
    return Token(4).count
}
fun globalShadow(): String = Token("global").text
fun scoped(): Int {
    class Item(val count: Int)
    var total = Item(1).count
    if (true) {
        class Inner(val text: String)
        total += Inner("abc").text.length
    }
    return total + Item(2).count
}
fun lambdaUse(): Int {
    class Item(val count: Int)
    val build: () -> Int = { Item(7).count }
    return build()
}
fun loopUse(): Int {
    var total = 0
    for (i in 1..3) {
        class Item(val count: Int)
        total += Item(i).count
    }
    return total
}
class Host {
    private class VersionCandidate(val revision: Int)
    fun privateType(value: Int): Any {
        class Holder(val candidate: VersionCandidate)
        val stored = Holder(candidate = VersionCandidate(value))
        return Holder(candidate = stored.candidate)
    }
    fun privateRead(value: Int): Int {
        class Holder(val candidate: VersionCandidate)
        val stored = Holder(candidate = VersionCandidate(value))
        return stored.candidate.revision
    }
    internal fun internalMake(value: Int): Any {
        class Entry(val count: Int)
        return Entry(value)
    }
    fun `member name`(value: Long): Any {
        class Entry(val value: Long)
        return Entry(value)
    }
}
object Factory {
    fun make(value: String): Any {
        class Entry(val text: String)
        return Entry(value)
    }
}

fun doUse(): Int {
    var count = 0
    do {
        class Item(val count: Int)
        count++
    } while (Item(count).count < 2)
    return count
}
