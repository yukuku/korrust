package localholders;

import java.lang.reflect.Modifier;
import java.util.Arrays;

public final class Caller {
    private static void check(boolean value) { if (!value) throw new AssertionError(); }
    private static Class<?> local(Object value, String name, Class<?> owner, String method, Class<?>... parameters) throws Exception {
        Class<?> type = value.getClass();
        check(type.isLocalClass());
        check(!type.isAnonymousClass());
        check(!type.isMemberClass());
        check(type.getCanonicalName() == null);
        check(type.getSimpleName().equals(name));
        check(Modifier.isFinal(type.getModifiers()));
        check(type.getEnclosingClass() == owner);
        check(type.getEnclosingMethod().equals(owner.getDeclaredMethod(method, parameters)));
        check(type.getDeclaredConstructors().length == 1);
        return type;
    }
    public static void main(String[] args) throws Exception {
        Object first = SourceKt.make(12, null);
        Class<?> entry = local(first, "Entry", SourceKt.class, "make", int.class, String.class);
        check(Arrays.equals(entry.getDeclaredConstructors()[0].getParameterTypes(), new Class<?>[]{int.class, String.class}));
        check(entry.getMethod("getCount").invoke(first).equals(12));
        check(entry.getMethod("getLabel").invoke(first) == null);
        entry.getMethod("setLabel", String.class).invoke(first, "changed");
        check(entry.getMethod("getLabel").invoke(first).equals("changed"));
        Object rebuilt = entry.getConstructor(int.class, String.class).newInstance(27, "new");
        check(entry.getMethod("getCount").invoke(rebuilt).equals(27));
        check(entry.getMethod("getLabel").invoke(rebuilt).equals("new"));
        Object second = SourceKt.second();
        Class<?> other = local(second, "Entry", SourceKt.class, "second");
        check(other != entry);
        check(Arrays.equals(other.getDeclaredConstructors()[0].getParameterTypes(), new Class<?>[]{String.class}));
        check(other.getMethod("getText").invoke(second).equals("second"));
        Object empty = SourceKt.empty();
        Class<?> emptyType = local(empty, "Empty", SourceKt.class, "empty");
        check(emptyType.getDeclaredConstructors()[0].getParameterCount() == 0);
        check(emptyType.getConstructor().newInstance().getClass() == emptyType);
        Object plain = SourceKt.plain(3);
        Class<?> plainType = local(plain, "Plain", SourceKt.class, "plain", int.class);
        check(Arrays.equals(plainType.getDeclaredConstructors()[0].getParameterTypes(), new Class<?>[]{int.class}));
        check(plainType.getDeclaredFields().length == 0);
        try { plainType.getDeclaredMethod("getInput"); throw new AssertionError("plain parameter became property"); }
        catch (NoSuchMethodException expected) {}
        Host host = new Host();
        Object privateValue = host.privateType(41);
        Class<?> privateHolder = local(privateValue, "Holder", Host.class, "privateType", int.class);
        Object candidate = privateHolder.getMethod("getCandidate").invoke(privateValue);
        check(candidate.getClass().getSimpleName().equals("VersionCandidate"));
        check(Arrays.equals(privateHolder.getDeclaredConstructors()[0].getParameterTypes(), new Class<?>[]{candidate.getClass()}));
        check(privateHolder.getConstructor(candidate.getClass()).newInstance(candidate).getClass() == privateHolder);
        check(host.privateRead(43) == 43);
        Object internal = Host.class.getMethod("internalMake$local_holders", int.class).invoke(host, 9);
        Class<?> internalType = local(internal, "Entry", Host.class, "internalMake$local_holders", int.class);
        check(internalType.getMethod("getCount").invoke(internal).equals(9));
        Object wide = Host.class.getMethod("member name", long.class).invoke(host, 42L);
        Class<?> wideType = local(wide, "Entry", Host.class, "member name", long.class);
        check(Arrays.equals(wideType.getDeclaredConstructors()[0].getParameterTypes(), new Class<?>[]{long.class}));
        check(wideType.getMethod("getValue").invoke(wide).equals(42L));
        Object text = Factory.INSTANCE.make("object");
        Class<?> objectType = local(text, "Entry", Factory.class, "make", String.class);
        check(Arrays.equals(objectType.getDeclaredConstructors()[0].getParameterTypes(), new Class<?>[]{String.class}));
        check(objectType.getMethod("getText").invoke(text).equals("object"));
        check(SourceKt.localShadow() == 4);
        check(SourceKt.globalShadow().equals("global"));
        check(SourceKt.scoped() == 6);
        check(SourceKt.lambdaUse() == 7);
        check(SourceKt.loopUse() == 6);
        check(SourceKt.doUse() == 2);
        System.out.println("local-named-classes-ok");
    }
}
