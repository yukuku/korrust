import callsprobe.Box
import callsprobe.GenericApi
fun bad(api: GenericApi<Box<Array<String>>>): Array<Box<Array<out String>>> = api.values()
