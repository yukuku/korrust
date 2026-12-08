package builderinference;

public final class Calls {
    private static void equal(String actual, String expected) {
        if (!expected.equals(actual)) throw new AssertionError(expected + " != " + actual);
    }
    public static void main(String[] args) {
        equal(ModelsKt.standard(), "AB");
        equal(ModelsKt.capacity(), "CD:CD");
        equal(ModelsKt.nullable(), "null:text");
        equal(ModelsKt.control(true), "capture01");
        equal(ModelsKt.control(false), "other01");
        equal(ModelsKt.expected().get(0).getText(), "expected");
        equal(ModelsKt.explicit(), "explicit");
        equal(ModelsKt.renamed(), "inherited:7");
        equal(ModelsKt.fromSource(), "source");
        equal(ModelsKt.extension(), "extension");
        equal(ModelsKt.overloadIsolation(), "isolated");
        equal(ModelsKt.expectedPair().get(0).getText(), "first");
        equal(ModelsKt.expectedPair().get(1).getText(), "second");
        equal(ModelsKt.fixedReceiver(), "fixed");
        equal(ModelsKt.widened(), "cat:dog");
        System.out.println("builder-inference-ok");
    }
}
