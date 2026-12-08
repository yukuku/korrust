fun bad(): Any {
    class First(val count: Int)
    class Second(val first: First)
    return Second(First(1))
}
