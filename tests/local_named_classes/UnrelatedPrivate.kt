class Unrelated { private class Hidden }
fun bad(): Any {
    class Holder(val value: Unrelated.Hidden)
    return 1
}
