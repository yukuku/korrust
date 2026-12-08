fun bad(): Any {
    do { class Item(val count: Int) } while (false)
    return Item(1)
}
