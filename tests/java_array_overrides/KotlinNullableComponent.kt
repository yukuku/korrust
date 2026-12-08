import arraycontracts.NonnullComponents
class Bad : NonnullComponents {
    override fun read(values: Array<String?>): Array<String?> = values
}
