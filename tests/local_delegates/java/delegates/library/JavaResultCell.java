package delegates.library;
import kotlin.reflect.KProperty;

public final class JavaResultCell {
    private int stored = 1;
    public int getValue(Object owner, KProperty<?> property) {
        Trace.INSTANCE.record("java", "javaValue", owner, property, "get");
        return stored;
    }
    public long setValue(Object owner, KProperty<?> property, int value) {
        Trace.INSTANCE.record("java", "javaValue", owner, property, "set");
        stored = value;
        return 123L;
    }
}
