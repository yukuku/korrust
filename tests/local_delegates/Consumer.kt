package localdelegates

import delegates.library.OrdinaryProvider
import delegates.library.InapplicableProvider
import delegates.library.AmbiguousProvider
import delegates.library.JavaResultCell
import delegates.library.ExternalCell
import delegates.library.environment
import kotlin.reflect.KProperty
import delegates.library.Trace
import delegates.library.NullableCell
import delegates.library.badFactory
import delegates.library.badProvider
import delegates.library.cell
import delegates.library.external
import delegates.library.getValue
import delegates.library.setValue
import delegates.library.provideDelegate
import delegates.library.provider
import delegates.library.lazyInit
import delegates.library.boot

val anchor: String = if (boot()) "anchor" else "other"
val initial: Int = initialize()
fun initialize(): Int {
    val initial by cell("init", "initial", 5)
    return initial
}

fun ordinary(): Int {
    val fixed by cell("fixed", "fixed", 2)
    var counter: Int by cell("counter", "counter", 3)
    val first = counter
    counter = first + fixed
    return counter
}
fun provisioned(): Int {
    var provided by provider("provided", "provided", 4)
    provided = provided + 2
    return provided
}
fun extension(): Int {
    var extension by external()
    extension += 2
    return extension
}
fun captures(): Int {
    var shared by cell("shared", "shared", 3)
    fun bump() { shared += 1 }
    val outer: () -> (() -> Int) = { ({ shared }) }
    val read: () -> Int = outer()
    val write: (Int) -> Unit = { shared = it }
    bump()
    write(read() + 2)
    return shared
}
fun shadow(): Int {
    var value by cell("outer", "value", 2)
    var total = value
    if (true) {
        val value by cell("inner", "value", 5)
        total += value
    }
    value = total
    return value
}
fun nullable(): String? {
    val text: String? by NullableCell()
    return text
}
fun lazyValue(): Int {
    val cached by lazy { lazyInit() }
    return cached + cached
}
fun updates(): Int {
    var updated by cell("updates", "updated", 2)
    val post = updated++
    val pre = ++updated
    updated += 3
    return post * 100 + pre * 10 + updated
}
fun initializationFailure(): Int {
    val broken by badFactory()
    Trace.note("after")
    return broken
}
fun provisionFailure(): Int {
    val providedBad by badProvider()
    Trace.note("after")
    return providedBad
}
fun setterFailure(): Int {
    var failed by cell("failed", "failed", 1)
    failed = -1
    Trace.note("after")
    return failed
}
class Host {
    fun member(): Int {
        var inside by cell("member", "inside", 2)
        inside += 1
        return inside
    }
}
class ExtensionHost {
    var delta: Int = 1
    operator fun ExternalCell.getValue(owner: Any?, property: KProperty<*>): Int {
        Trace.record(site, name, owner, property, "get")
        return stored + delta
    }
    operator fun ExternalCell.setValue(owner: Any?, property: KProperty<*>, value: Int) {
        Trace.record(site, name, owner, property, "set")
        stored = value - delta
    }
    fun use(): Int {
        var scoped by environment()
        val read: () -> Int = { scoped }
        val write: (Int) -> Unit = { scoped = it }
        val first = read()
        delta = 10
        write(20)
        return first * 100 + read()
    }
}
class BootHost {
    companion object {
        val token: String = if (boot()) "class" else "other"
        val loaded: Int = load()
        fun load(): Int {
            val staged by cell("classInit", "staged", 9)
            return staged
        }
    }
}
fun declarations(): Int {
    fun inner(): Int {
        val local by cell("function", "local", 3)
        return local
    }
    val action: () -> Int = {
        var lambda by cell("lambda", "lambda", 4)
        lambda += inner()
        lambda
    }
    return action()
}
fun getterFailure(): Int {
    val unread by cell("getterFailure", "unread", -99)
    return unread
}
class SourceResultCell(var stored: Int) {
    operator fun getValue(owner: Any?, property: KProperty<*>): Int {
        Trace.record("source", "sourceValue", owner, property, "get")
        return stored
    }
    operator fun setValue(owner: Any?, property: KProperty<*>, value: Int): Int {
        Trace.record("source", "sourceValue", owner, property, "set")
        stored = value
        return 123
    }
}
fun discardedResults(): Int {
    var sourceValue by SourceResultCell(1)
    var javaValue by JavaResultCell()
    sourceValue = 7
    javaValue = 9
    return sourceValue * 10 + javaValue
}

fun optionalProviders(): Int {
    val ordinary by OrdinaryProvider()
    val wrongOwner by InapplicableProvider()
    val ambiguous by AmbiguousProvider()
    return ordinary * 100 + wrongOwner * 10 + ambiguous
}
