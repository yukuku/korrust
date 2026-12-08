import callsprobe.Stub
import callsprobe.returns
fun bad(stub: Stub<Array<String>>): Array<String> = stub returns arrayOf<String?>(null)
