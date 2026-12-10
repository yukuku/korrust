package genericdelegates

fun <T> plain(input: T): T {
    val generic by Cell(input)
    return generic
}

fun <T : CharSequence> nested(input: List<T>): List<T> {
    val elements: List<T> by Cell(input)
    return elements
}

fun <T> concrete(input: T): String {
    val text by Cell("ok")
    return text
}

class Host<out T : CharSequence>(val input: T) {
    fun read(): T {
        val stored: T by Cell(input)
        return stored
    }

    fun <U : Number> method(value: U): U {
        val number: U by Cell(value)
        return number
    }
}
