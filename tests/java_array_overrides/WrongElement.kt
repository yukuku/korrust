import platformapi.ArrayApi
abstract class Bad : ArrayApi() {
    override fun read(values: Array<Int>?): Array<Int>? = values
}
