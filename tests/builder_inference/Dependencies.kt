package builderinference.dependency

open class Sink<T>(protected val values: MutableList<T>) {
    fun accept(value: T) { values.add(value) }
}

class Crate<T>(values: MutableList<T>) : Sink<T>(values) {
    fun contents(): List<T> = values
    fun <T> echo(value: T): T = value
    fun choose(value: T, marker: String) { values.add(value) }
    fun choose(value: Int, marker: Int) {}
}

fun <T> assemble(action: Crate<T>.() -> Unit): List<T> {
    val crate = Crate<T>(mutableListOf<T>())
    action(crate)
    return crate.contents()
}

fun <T> Crate<T>.supply(value: T) { accept(value) }

open class Animal(val name: String)
class Cat : Animal("cat")
class Dog : Animal("dog")

fun <T : Number> numeric(action: Crate<T>.() -> Unit): List<T> {
    val crate = Crate<T>(mutableListOf<T>())
    action(crate)
    return crate.contents()
}

fun <T> paired(first: Crate<T>.() -> Unit, second: Crate<T>.() -> Unit): List<T> {
    val crate = Crate<T>(mutableListOf<T>())
    first(crate)
    second(crate)
    return crate.contents()
}

fun <T> inspect(value: T, action: T.() -> Unit): T {
    action(value)
    return value
}
