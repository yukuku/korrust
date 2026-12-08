import arraycontracts.NullableRoot
class Bad : NullableRoot {
    override fun read(values: Array<String>): Array<String> = values
}
