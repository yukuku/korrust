import arraycontracts.Projected
class Bad : Projected {
    override fun read(values: Array<String>?): Array<String>? = values
}
