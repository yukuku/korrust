import strictarrays.StrictApi
class Bad : StrictApi() {
    override fun read(values: Array<String>): Array<String?> = arrayOfNulls<String>(0)
}
