@file:JvmName("Gateway")
@file:JvmMultifileClass
package facade.probe

fun answer(seed: Int = 7): Int = seed + 1
fun twice(seed: Int): Int = seed * 2
fun <T> choose(seed: T, fallback: T = seed): T = fallback
fun String.tag(suffix: String = "tail"): String = this + ":" + suffix

@JvmName("renamedJvm")
fun sourceNamed(seed: Int = 11): Int = seed + 2
