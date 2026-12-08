package dispatch.consumer
import dispatch.broken.Broken
fun bad(target: Broken): Int = target.read()
