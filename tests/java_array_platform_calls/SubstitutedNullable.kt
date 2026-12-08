import callsprobe.GenericApi
fun bad(api: GenericApi<Array<String>>): Array<Array<String?>> = api.values()
