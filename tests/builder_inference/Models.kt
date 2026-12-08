package builderinference

import builderinference.dependency.supply

data class Entry(val text: String)

fun standard(): String {
    val values = buildList {
        add(Entry("A"))
        add(Entry("B"))
    }
    return values[0].text + values[1].text
}

private var trace: String = ""
private fun entry(value: String): Entry {
    trace += value
    return Entry(value)
}

fun capacity(): String {
    trace = ""
    val values = buildList(capacity = 2) {
        add(entry("C"))
        val value = Entry("D").apply { trace += text }
        add(value)
    }
    return trace + ":" + values[0].text + values[1].text
}

fun nullable(): String {
    val values = buildList {
        add(null)
        add("text")
    }
    return (values[0] ?: "null") + ":" + (values[1] ?: "missing")
}

fun control(flag: Boolean): String {
    val captured = "capture"
    val values = buildList {
        if (flag) { add(Entry(captured)) } else { add(Entry("other")) }
        for (index in 0..1) { add(Entry(index.toString())) }
    }
    return values[0].text + values[1].text + values[2].text
}

fun expected(): List<Entry> = buildList { add(Entry("expected")) }
fun explicit(): String = buildList<Entry> { add(Entry("explicit")) }[0].text

fun <T> sourceAssembly(action: builderinference.dependency.Crate<T>.() -> Unit): List<T> =
    builderinference.dependency.assemble(action)

fun renamed(): String {
    val values = builderinference.dependency.assemble {
        accept(Entry("inherited"))
        val number = echo(7)
        accept(Entry(number.toString()))
    }
    return values[0].text + ":" + values[1].text
}

fun fromSource(): String {
    val values = sourceAssembly { accept(Entry("source")) }
    return values[0].text
}

fun widened(): String {
    val values = buildList {
        add(builderinference.dependency.Cat())
        add(builderinference.dependency.Dog())
    }
    return values[0].name + ":" + values[1].name
}

fun extension(): String {
    val values = builderinference.dependency.assemble { supply(Entry("extension")) }
    return values[0].text
}

fun overloadIsolation(): String {
    val values = builderinference.dependency.assemble {
        choose(7, 1)
        accept(Entry("isolated"))
    }
    return values[0].text
}

fun inferred() = buildList { add(Entry("exported")) }

fun expectedPair(): List<Entry> = builderinference.dependency.paired(
    first = { accept(Entry("first")) },
    second = { accept(Entry("second")) },
)

fun fixedReceiver(): String = builderinference.dependency.inspect(Entry("fixed")) { text.length }.text
