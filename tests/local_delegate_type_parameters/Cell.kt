package genericdelegates

import kotlin.reflect.KProperty

lateinit var observed: KProperty<*>

class Cell<V>(val value: V) {
    operator fun getValue(owner: Any?, property: KProperty<*>): V {
        observed = property
        return value
    }
}
