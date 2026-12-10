package delegates.library

import kotlin.reflect.KProperty

object Trace {
    private val properties = HashMap<String, KProperty<*>>()
    var events: String = ""
    var last: Cell? = null
    val failure = IllegalStateException("expected delegate failure")
    fun reset() { events = ""; last = null }
    fun note(event: String) { events += event + ";" }
    fun property(site: String): KProperty<*> = properties[site]!!
    fun record(site: String, name: String, owner: Any?, property: KProperty<*>, event: String) {
        if (owner != null || property.name != name) throw AssertionError("delegate owner/name")
        val previous = properties[site]
        if (previous != null && previous !== property) throw AssertionError("unstable property identity")
        properties[site] = property
        note(site + ":" + event)
    }
}
class Cell(val site: String, val name: String, var stored: Int) {
    operator fun getValue(owner: Any?, property: KProperty<*>): Int {
        Trace.record(site, name, owner, property, "get")
        if (stored == -99) throw Trace.failure
        return stored
    }
    operator fun setValue(owner: Any?, property: KProperty<*>, value: Int) {
        Trace.record(site, name, owner, property, "set")
        if (value < 0) throw Trace.failure
        stored = value
    }
}
fun cell(site: String, name: String, value: Int): Cell {
    Trace.note(site + ":factory")
    val result = Cell(site, name, value)
    Trace.last = result
    return result
}
class Provider(val cell: Cell, val fails: Boolean) {
    operator fun provideDelegate(owner: Any?, property: KProperty<*>): Cell {
        Trace.record(cell.site, cell.name, owner, property, "provide")
        if (fails) throw Trace.failure
        return cell
    }
}
fun provider(site: String, name: String, value: Int): Provider = Provider(cell(site, name, value), false)
fun badProvider(): Provider = Provider(cell("badProvide", "providedBad", 1), true)
fun badFactory(): Cell { Trace.note("init:fail"); throw Trace.failure }
class ExternalCell(val site: String, val name: String, var stored: Int)
class ExternalProvider(val cell: ExternalCell)
fun external(): ExternalProvider { Trace.note("extension:factory"); return ExternalProvider(ExternalCell("extension", "extension", 5)) }
operator fun ExternalProvider.provideDelegate(owner: Any?, property: KProperty<*>): ExternalCell {
    Trace.record(cell.site, cell.name, owner, property, "provide")
    return cell
}
operator fun ExternalCell.getValue(owner: Any?, property: KProperty<*>): Int {
    Trace.record(site, name, owner, property, "get")
    return stored
}
operator fun ExternalCell.setValue(owner: Any?, property: KProperty<*>, value: Int) {
    Trace.record(site, name, owner, property, "set")
    stored = value
}
class NullableCell {
    operator fun getValue(owner: Any?, property: KProperty<*>): String? {
        Trace.record("nullable", "text", owner, property, "get")
        return null
    }
}
class NonOperator { fun getValue(owner: Any?, property: KProperty<*>): Int = 1 }
class ReadOnly { operator fun getValue(owner: Any?, property: KProperty<*>): Int = 1 }
class WrongThis { operator fun getValue(owner: String, property: KProperty<*>): Int = 1 }
class WrongSetType {
    operator fun getValue(owner: Any?, property: KProperty<*>): Int = 1
    operator fun setValue(owner: Any?, property: KProperty<*>, value: String) {}
}
fun lazyInit(): Int { Trace.note("lazy:init"); return 7 }

fun boot(): Boolean { Trace.note("anchor:init"); return true }

fun environment(): ExternalCell { Trace.note("lexical:factory"); return ExternalCell("lexical", "scoped", 2) }

class OrdinaryProvider {
    fun provideDelegate(owner: Any?, property: KProperty<*>): OrdinaryProvider = throw AssertionError()
    operator fun getValue(owner: Any?, property: KProperty<*>): Int = 1
}
class InapplicableProvider {
    operator fun provideDelegate(owner: String, property: KProperty<*>): InapplicableProvider = throw AssertionError()
    operator fun getValue(owner: Any?, property: KProperty<*>): Int = 2
}
class AmbiguousProvider {
    operator fun provideDelegate(owner: String?, property: KProperty<*>): AmbiguousProvider = throw AssertionError()
    operator fun provideDelegate(owner: Number?, property: KProperty<*>): AmbiguousProvider = throw AssertionError()
    operator fun getValue(owner: Any?, property: KProperty<*>): Int = 3
}
