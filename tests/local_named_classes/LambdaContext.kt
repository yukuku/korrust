fun bad(): Any {
    val build: () -> Any = { class Value; Value() }
    return build()
}
