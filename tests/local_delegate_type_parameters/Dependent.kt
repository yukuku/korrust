package genericdelegates

fun <T, U : T> dependent(input: Cell<U>): U {
    val result: U by input
    return result
}
