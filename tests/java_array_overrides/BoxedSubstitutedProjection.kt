import platformapi.Box
import platformapi.BoxedArrays
class Bad : BoxedArrays<Array<String>> {
    override fun count(values: Array<Box<Array<out String>>>): Int = values.size
}
