fun bad(): Int {
    class Value(val count: Int)
    val value = Value(1)
    value.count = 2
    return value.count
}
