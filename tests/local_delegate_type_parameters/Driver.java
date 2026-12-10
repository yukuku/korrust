package genericdelegates;

import java.util.List;
import kotlin.reflect.KTypeParameter;

public final class Driver {
    private static void check(boolean condition) {
        if (!condition) throw new AssertionError();
    }

    private static void property(String name, String type, String... parameters) {
        var property = CellKt.getObserved();
        check(name.equals(property.getName()));
        check(type.equals(property.getReturnType().toString()));
        var actual = property.getTypeParameters().stream().map((KTypeParameter p) ->
            p.getName() + "/" + p.getVariance() + "/" + p.isReified() + "/" + p.getUpperBounds()
        ).toList();
        if (!actual.equals(List.of(parameters))) throw new AssertionError(name + " " + actual);
    }

    public static void main(String[] args) {
        check(PropertiesKt.concrete(1).equals("ok"));
        property("text", "kotlin.String");
        check(PropertiesKt.plain("ok").equals("ok"));
        property("generic", "T", "T/INVARIANT/false/[kotlin.Any?]");
        check(PropertiesKt.nested(List.of("ok")).equals(List.of("ok")));
        property("elements", "kotlin.collections.List<T>", "T/INVARIANT/false/[kotlin.CharSequence]");
        var host = new Host<>("ok");
        check(host.read().equals("ok"));
        property("stored", "T", "T/OUT/false/[kotlin.CharSequence]");
        check(host.method(7) == 7);
        property("number", "U", "U/INVARIANT/false/[kotlin.Number]");
        System.out.println("OK");
    }
}
