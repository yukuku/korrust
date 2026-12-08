import platformapi.ArrayApi
abstract class Bad : ArrayApi() {
    override fun required(values: Array<String>?): Array<String> = values!!
}
