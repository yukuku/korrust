package arraycalls
import callsprobe.Api
import callsprobe.Box
import callsprobe.GenericApi
import callsprobe.stub
import callsprobe.returns
import java.lang.reflect.InvocationHandler

fun words(): Array<String> = Api.words()
fun nullableWords(): Array<String?> = Api.words()
fun projectedWords(): Array<out String?> = Api.words()
fun optional(): Array<String>? = Api.missing()
fun annotatedOptional(): Array<String>? = Api.optional()
fun requiredNull(): Array<String> = Api.missing()
fun args(absent: Boolean): Array<Any?> = Api.args(absent) ?: emptyArray()
fun handler(target: Any): InvocationHandler = InvocationHandler { _, method, args -> method.invoke(target, *(args ?: emptyArray())) }
fun generic(): Array<String> = stub(Api.words()) returns arrayOf("provided")
fun genericNullable(): Array<String?> = stub(Api.words()) returns arrayOf<String?>(null)
fun nested(): Array<Array<String>?> = Api.nested()
fun nestedNullable(): Array<Array<String?>?> = Api.nested()
fun genericArrays(api: GenericApi<Array<String>>): Array<Array<String>> = api.values()
fun genericNullableArrays(api: GenericApi<Array<String>>): Array<Array<String>?> = api.values()
fun genericBoxes(api: GenericApi<Box<Array<String>>>): Array<Box<Array<String>>> = api.values()
