class Outer<T> {
    fun bad(item: T): Any {
        class Value(val item: T)
        return Value(item)
    }
}
