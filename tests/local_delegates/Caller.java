package localdelegates;

import delegates.library.Trace;
import java.lang.reflect.Modifier;

public final class Caller {
    private static void check(boolean value) { if (!value) throw new AssertionError(); }
    private static void events(String expected) {
        if (!Trace.INSTANCE.getEvents().equals(expected)) throw new AssertionError(Trace.INSTANCE.getEvents());
        Trace.INSTANCE.reset();
    }
    public static void exercise() throws Exception {
        Trace.INSTANCE.reset();
        check(ConsumerKt.getAnchor().equals("anchor") && ConsumerKt.getInitial() == 5);
        int modifiers = ConsumerKt.class.getDeclaredField("anchor").getModifiers();
        check(Modifier.isStatic(modifiers) && Modifier.isFinal(modifiers));
        events("anchor:init;init:factory;init:get;");
        check(BootHost.Companion.getToken().equals("class") && BootHost.Companion.getLoaded() == 9);
        check(Modifier.isFinal(BootHost.class.getDeclaredField("token").getModifiers()));
        events("anchor:init;classInit:factory;classInit:get;");
        for (int iteration = 0; iteration < 2; iteration++) {
            check(ConsumerKt.optionalProviders() == 123);
            check(ConsumerKt.discardedResults() == 79);
            events("source:set;java:set;source:get;java:get;");
            check(ConsumerKt.declarations() == 7);
            events("lambda:factory;lambda:get;function:factory;function:get;lambda:set;lambda:get;");
            check(ConsumerKt.ordinary() == 5);
            events("fixed:factory;counter:factory;counter:get;fixed:get;counter:set;counter:get;");
            check(ConsumerKt.provisioned() == 6);
            events("provided:factory;provided:provide;provided:get;provided:set;provided:get;");
            check(ConsumerKt.extension() == 7);
            events("extension:factory;extension:provide;extension:get;extension:set;extension:get;");
            check(ConsumerKt.captures() == 6);
            events("shared:factory;shared:get;shared:set;shared:get;shared:set;shared:get;");
            check(ConsumerKt.shadow() == 7);
            events("outer:factory;outer:get;inner:factory;inner:get;outer:set;outer:get;");
            check(Trace.INSTANCE.property("outer") != Trace.INSTANCE.property("inner"));
            check(ConsumerKt.nullable() == null);
            events("nullable:get;");
            check(ConsumerKt.lazyValue() == 14);
            events("lazy:init;");
            check(ConsumerKt.updates() == 247);
            events("updates:factory;updates:get;updates:set;updates:get;updates:set;updates:get;updates:get;updates:set;updates:get;");
            check(new ExtensionHost().use() == 320);
            events("lexical:factory;lexical:get;lexical:set;lexical:get;");
            check(new Host().member() == 3);
            events("member:factory;member:get;member:set;member:get;");
        }
        try { ConsumerKt.getterFailure(); throw new AssertionError("getter failure swallowed"); }
        catch (IllegalStateException failure) { check(failure == Trace.INSTANCE.getFailure()); }
        events("getterFailure:factory;getterFailure:get;");
        try { ConsumerKt.initializationFailure(); throw new AssertionError("initializer failure swallowed"); }
        catch (IllegalStateException failure) { check(failure == Trace.INSTANCE.getFailure()); }
        events("init:fail;");
        try { ConsumerKt.provisionFailure(); throw new AssertionError("provider failure swallowed"); }
        catch (IllegalStateException failure) { check(failure == Trace.INSTANCE.getFailure()); }
        events("badProvide:factory;badProvide:provide;");
        try { ConsumerKt.setterFailure(); throw new AssertionError("setter failure swallowed"); }
        catch (IllegalStateException failure) { check(failure == Trace.INSTANCE.getFailure()); }
        check(Trace.INSTANCE.getLast().getStored() == 1);
        events("failed:factory;failed:set;");
    }
    public static void main(String[] args) throws Exception {
        exercise();
        System.out.println("local-delegates-runtime-ok");
    }
}
