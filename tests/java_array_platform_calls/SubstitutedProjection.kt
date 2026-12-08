import callsprobe.GenericApi
fun bad(api: GenericApi<Array<String>>): Array<Array<out String>> = api.values()
