package dispatch.consumer
import dispatch.library.Ordinary
fun bad(target: Ordinary): String = target.combine(amount = "wrong")
