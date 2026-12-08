import arrayconsumers.ConsumerKt;
import arrayconsumers.InvariantChoice;
import arrayconsumers.GenericChoice;
import arrayconsumers.BoxedChoice;
import arrayconsumers.ProjectedChoice;
import arrayconsumers.StrictChoice;
import platformapi.ArrayApi;
import platformapi.GenericArrays;
import platformapi.BoxedArrays;
import platformapi.Box;
import strictarrays.StrictApi;

public final class Caller {
    private static void check(boolean value) {
        if (!value) throw new AssertionError();
    }
    private static void arrays(ArrayApi api) throws Exception {
        String[] values = new String[]{"first", null};
        check(api.read(values) == values);
        check(api.read(null) == null);
        String[][] nested = new String[][]{values, null, new String[0]};
        check(api.nested(nested) == nested);
        check(api.nested(null) == null);
        check(api.optional(values) == values);
        check(api.optional(null) == null);
        check(api.required(values) == values);
        try { api.required(null); throw new AssertionError("nonnull array root accepted null"); }
        catch (NullPointerException expected) {}
        check(api.getClass().getDeclaredMethod("read", String[].class).getReturnType() == String[].class);
        check(api.getClass().getDeclaredMethod("nested", String[][].class).getReturnType() == String[][].class);
    }
    @SuppressWarnings("unchecked")
    public static void main(String[] args) throws Exception {
        arrays(new InvariantChoice());
        arrays(new ProjectedChoice());
        arrays(ConsumerKt.anonymous());
        StrictApi strict = new StrictChoice();
        String[] values = new String[]{"strict"};
        check(strict.read(values) == values);
        try { strict.read(null); throw new AssertionError("strict package root accepted null"); }
        catch (NullPointerException expected) {}
        GenericArrays<String[]> generic = new GenericChoice();
        check(generic.count(new String[][]{{"first"}, {"second"}}) == 2);
        BoxedArrays<String[]> boxed = new BoxedChoice();
        check(boxed.count(new Box[]{new Box<String[]>(), new Box<String[]>()}) == 2);
        System.out.println("java-array-overrides-ok");
    }
}
