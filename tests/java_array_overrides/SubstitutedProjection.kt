import platformapi.GenericArrays
class Bad : GenericArrays<Array<String>> {
    override fun count(values: Array<Array<out String>>): Int = values.size
}
