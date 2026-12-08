package dispatch.consumer

import dispatch.library.Contract
import dispatch.library.ContractOverride
import dispatch.library.Override
import dispatch.library.decorateTop
import dispatch.library.DeferredContract
import dispatch.library.Extensions.Companion.decorate
import dispatch.library.Extensions.Companion.wide
import dispatch.library.Ordinary
import dispatch.library.contract
import dispatch.library.explode
import dispatch.library.number
import dispatch.library.ordinary
import dispatch.library.text

fun extensionDefault(): String = text(1, "receiver").decorate()
fun extensionNamed(): String = text(1, "receiver").decorate(amount = number(2, 9))
fun extensionExplicit(): String = text(1, "receiver").decorate(text(2, "explicit"), number(3, 7))
fun extensionFailure(): String = text(1, "receiver").decorate(prefix = explode())
fun classDefault(): String = ordinary(1).combine()
fun classNamed(): String = ordinary(1).combine(amount = number(2, 9))
fun classBranch(target: Ordinary, choose: Boolean): String = if (choose) target.combine() else target.combine(prefix = "chosen")
fun interfaceDefault(): String = contract(1).combine()
fun interfaceNamed(): String = contract(1).combine(amount = number(2, 9))
fun interfaceBranch(target: Contract, choose: Boolean): String = if (choose) target.combine() else target.combine(prefix = "chosen")
fun dependentDefault(target: Ordinary): Int = target.dependent()
fun dependentExplicit(target: Ordinary): Int = target.dependent(first = number(9, 8))
fun wideDefault(target: Ordinary): Int = target.wide()
fun wideExplicit(target: Ordinary): Int = target.wide(p31 = number(9, 9))
suspend fun classSuspend(target: Ordinary): String { val resumed = target.deferred(); return resumed + "!" }
suspend fun interfaceSuspend(target: DeferredContract): String { val resumed = target.deferred(); return resumed + "?" }

fun extensionWide(): Int = text(9, "receiver").wide()
fun extensionWideExplicit(): Int = text(9, "receiver").wide(p31 = number(8, 9))
class Initialized(target: Contract) { val result: String = target.combine() }
fun callback(target: Contract): () -> String = { target.combine() }
object ObjectOwner { fun read(target: Contract): String = target.combine() }

fun inheritedFacade(value: String): Boolean = value.contains("needle")
fun topExtension(): String = text(1, "receiver").decorateTop()
fun inheritedClass(target: Override): String = target.combine()
fun inheritedInterface(target: ContractOverride): String = target.combine()
