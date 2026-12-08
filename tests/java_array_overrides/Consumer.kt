package arrayconsumers
import platformapi.ArrayApi
import platformapi.Box
import platformapi.BoxedArrays
import platformapi.GenericArrays
import strictarrays.StrictApi

class InvariantChoice : ArrayApi() {
    override fun read(values: Array<String>?): Array<String>? = values
    override fun nested(values: Array<Array<String>?>?): Array<Array<String>?>? = values
    override fun optional(values: Array<String>?): Array<String>? = values
    override fun required(values: Array<String>): Array<String> = values
}
class ProjectedChoice : ArrayApi() {
    override fun read(values: Array<out String?>?): Array<out String?>? = values
    override fun nested(values: Array<out Array<out String?>?>?): Array<out Array<out String?>?>? = values
    override fun optional(values: Array<out String?>?): Array<out String?>? = values
    override fun required(values: Array<out String?>): Array<out String?> = values
}
class StrictChoice : StrictApi() {
    override fun read(values: Array<out String>): Array<out String> = values
}
fun anonymous(): ArrayApi = object : ArrayApi() {
    override fun read(values: Array<out String?>?): Array<out String?>? = values
    override fun nested(values: Array<out Array<out String?>?>?): Array<out Array<out String?>?>? = values
    override fun optional(values: Array<out String?>?): Array<out String?>? = values
    override fun required(values: Array<out String?>): Array<out String?> = values
}

class GenericChoice : GenericArrays<Array<String>> {
    override fun count(values: Array<Array<String>>): Int = values.size
}
class BoxedChoice : BoxedArrays<Array<String>> {
    override fun count(values: Array<Box<Array<String>>>): Int = values.size
}
