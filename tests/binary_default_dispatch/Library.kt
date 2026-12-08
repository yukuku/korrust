package dispatch.library

import kotlin.coroutines.Continuation
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlin.coroutines.suspendCoroutine

private var order = 0L
private var waiting: Continuation<String>? = null
val expectedFailure = IllegalStateException("expected default failure")
fun reset() { order = 0L }
fun events(): Long = order
fun number(tag: Int, value: Int): Int { order = order * 10L + tag; return value }
fun text(tag: Int, value: String): String { order = order * 10L + tag; return value }
fun explode(): String { number(7, 0); throw expectedFailure }
fun finish(value: String) { val next = waiting!!; waiting = null; next.resume(value) }
fun fail() { val next = waiting!!; waiting = null; next.resumeWithException(expectedFailure) }
suspend fun pause(): String = suspendCoroutine { waiting = it }
fun String.decorateTop(prefix: String = text(3, "top")): String = this + ":" + prefix

class Extensions {
    companion object {
        fun String.decorate(prefix: String = text(3, "default"), amount: Int = number(4, 2)): String =
            this + ":" + prefix + ":" + amount
        fun String.wide(
            p0: Int = number(1, 1),
            p1: Int = 0,
            p2: Int = 0,
            p3: Int = 0,
            p4: Int = 0,
            p5: Int = 0,
            p6: Int = 0,
            p7: Int = 0,
            p8: Int = 0,
            p9: Int = 0,
            p10: Int = 0,
            p11: Int = 0,
            p12: Int = 0,
            p13: Int = 0,
            p14: Int = 0,
            p15: Int = 0,
            p16: Int = 0,
            p17: Int = 0,
            p18: Int = 0,
            p19: Int = 0,
            p20: Int = 0,
            p21: Int = 0,
            p22: Int = 0,
            p23: Int = 0,
            p24: Int = 0,
            p25: Int = 0,
            p26: Int = 0,
            p27: Int = 0,
            p28: Int = 0,
            p29: Int = 0,
            p30: Int = 0,
            p31: Int = number(2, 2),
        ): Int = p0 + p31 + length
    }
}

open class Ordinary {
    open fun combine(prefix: String = text(3, "base"), amount: Int = number(4, 2)): String =
        prefix + ":" + amount
    fun dependent(first: Int = number(1, 5), second: Int = number(2, first + 1)): Int = first * 10 + second
    fun wide(
        p0: Int = number(1, 1),
        p1: Int = 0,
        p2: Int = 0,
        p3: Int = 0,
        p4: Int = 0,
        p5: Int = 0,
        p6: Int = 0,
        p7: Int = 0,
        p8: Int = 0,
        p9: Int = 0,
        p10: Int = 0,
        p11: Int = 0,
        p12: Int = 0,
        p13: Int = 0,
        p14: Int = 0,
        p15: Int = 0,
        p16: Int = 0,
        p17: Int = 0,
        p18: Int = 0,
        p19: Int = 0,
        p20: Int = 0,
        p21: Int = 0,
        p22: Int = 0,
        p23: Int = 0,
        p24: Int = 0,
        p25: Int = 0,
        p26: Int = 0,
        p27: Int = 0,
        p28: Int = 0,
        p29: Int = 0,
        p30: Int = 0,
        p31: Int = number(2, 2),
        p32: Int = number(3, 3),
    ): Int = p0 + p31 + p32
    suspend fun deferred(prefix: String = text(5, "class")): String = prefix + ":" + pause()
}

class Override : Ordinary() {
    override fun combine(prefix: String, amount: Int): String = "override:" + prefix + ":" + amount
}
fun ordinary(tag: Int): Ordinary { number(tag, 0); return Override() }

interface Contract {
    fun combine(prefix: String = text(3, "face"), amount: Int = number(4, 2)): String = prefix + ":" + amount
}
class ContractOverride : Contract {
    override fun combine(prefix: String, amount: Int): String = "face-override:" + prefix + ":" + amount
}
fun contract(tag: Int): Contract { number(tag, 0); return ContractOverride() }

interface DeferredContract {
    suspend fun deferred(prefix: String = text(6, "interface")): String = prefix + ":" + pause()
}
class DeferredImplementation : DeferredContract
