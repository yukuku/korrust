import arraycontracts.Projected
fun bad(): Projected = object : Projected {
    override fun read(values: Array<String>?): Array<String>? = values
}
