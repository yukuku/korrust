package callsprobe
class Stub<T>
fun <T> stub(value: T): Stub<T> = Stub()
infix fun <T> Stub<T>.returns(value: T): T = value
