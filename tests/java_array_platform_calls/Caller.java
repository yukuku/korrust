package arraycalls;

import callsprobe.Api;
import callsprobe.Box;
import callsprobe.GenericApi;
import java.lang.reflect.InvocationHandler;

public final class Caller {
    private static void check(boolean value) { if (!value) throw new AssertionError(); }
    @SuppressWarnings("unchecked")
    public static void main(String[] args) throws Throwable {
        check(ConsumerKt.words() == Api.words());
        check(ConsumerKt.nullableWords() == Api.words());
        check(ConsumerKt.projectedWords() == Api.words());
        check(ConsumerKt.nullableWords()[1] == null);
        check(ConsumerKt.optional() == null);
        check(ConsumerKt.annotatedOptional() == null);
        try { ConsumerKt.requiredNull(); throw new AssertionError("missing Java null check"); }
        catch (NullPointerException expected) {}
        check(ConsumerKt.args(false) == Api.args(false));
        Object[] empty = ConsumerKt.args(true);
        check(empty.length == 0 && empty.getClass() == Object[].class);
        Api target = new Api();
        InvocationHandler handler = ConsumerKt.handler(target);
        Object[] joined = (Object[]) handler.invoke(new Object(), Api.class.getMethod("join", Object.class, Object.class), new Object[]{"forwarded", null});
        check(joined.length == 2 && joined[0].equals("forwarded") && joined[1] == null);
        check(handler.invoke(new Object(), Api.class.getMethod("none"), null).equals("empty"));
        check(ConsumerKt.generic().length == 1 && ConsumerKt.generic()[0].equals("provided"));
        check(ConsumerKt.genericNullable().length == 1 && ConsumerKt.genericNullable()[0] == null);
        check(ConsumerKt.nested() == Api.nested());
        check(ConsumerKt.nestedNullable() == Api.nested());
        check(ConsumerKt.nestedNullable()[0][1] == null && ConsumerKt.nestedNullable()[1] == null);
        String[][] values = new String[][]{new String[]{"precise"}};
        GenericApi<String[]> api = () -> values;
        check(ConsumerKt.genericArrays(api) == values);
        check(ConsumerKt.genericNullableArrays(api) == values);
        Box<String[]>[] boxes = new Box[]{new Box<String[]>()};
        GenericApi<Box<String[]>> boxed = () -> boxes;
        check(ConsumerKt.genericBoxes(boxed) == boxes);
        System.out.println("java-array-platform-calls-ok");
    }
}
