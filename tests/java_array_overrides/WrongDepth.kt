import platformapi.ArrayApi
abstract class Bad : ArrayApi() {
    override fun read(values: Array<Array<String>>?): Array<Array<String>>? = values
}
