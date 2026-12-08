package dispatch.consumer
import dispatch.library.DeferredContract
fun bad(target: DeferredContract): String = target.deferred()
