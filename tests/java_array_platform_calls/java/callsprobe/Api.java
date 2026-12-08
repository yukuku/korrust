package callsprobe;
import org.jetbrains.annotations.Nullable;
public final class Api {
    private static final String[] WORDS = new String[]{"first", null};
    private static final Object[] ARGS = new Object[]{"argument", null};
    private static final String[][] NESTED = new String[][]{WORDS, null};
    public static String[] words() { return WORDS; }
    public static String[] missing() { return null; }
    @Nullable public static String[] optional() { return null; }
    public static Object[] args(boolean absent) { return absent ? null : ARGS; }
    public static String[][] nested() { return NESTED; }
    public Object[] join(Object first, Object second) { return new Object[]{first, second}; }
    public String none() { return "empty"; }
}
