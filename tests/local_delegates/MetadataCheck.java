package localdelegates;

import java.util.HashSet;
import kotlin.Metadata;
import kotlin.reflect.KMutableProperty0;
import kotlin.reflect.KProperty;
import kotlin.reflect.KProperty0;
import kotlin.reflect.jvm.ReflectJvmMapping;
import delegates.library.Trace;
import org.jetbrains.kotlin.metadata.ProtoBuf;
import org.jetbrains.kotlin.metadata.deserialization.Flags;
import org.jetbrains.kotlin.metadata.deserialization.TypeTable;
import org.jetbrains.kotlin.metadata.jvm.JvmProtoBuf;
import org.jetbrains.kotlin.metadata.jvm.deserialization.JvmProtoBufUtil;

public final class MetadataCheck {
    private static void check(boolean value) { if (!value) throw new AssertionError(); }
    private static void references(String site, String name, String type, boolean mutable) {
        KProperty<?> property = Trace.INSTANCE.property(site);
        check(property instanceof KProperty0<?>);
        check((property instanceof KMutableProperty0<?>) == mutable);
        check(property.getName().equals(name));
        check(property.getReturnType().toString().equals(type));
        check(property.getVisibility() == null && property.getParameters().isEmpty());
        check(ReflectJvmMapping.getJavaField(property) == null);
        try { property.call(); throw new AssertionError("local property call was exposed"); }
        catch (UnsupportedOperationException expected) {}
        try { property.getGetter().call(); throw new AssertionError("local getter call was exposed"); }
        catch (UnsupportedOperationException expected) {}
    }
    private static void cache(Class<?> owner, String site) throws Exception {
        var field = owner.getDeclaredField("$$delegatedProperties");
        check(field.isSynthetic() && java.lang.reflect.Modifier.isStatic(field.getModifiers()) && java.lang.reflect.Modifier.isFinal(field.getModifiers()));
        field.setAccessible(true);
        boolean found = false;
        for (Object value : (Object[]) field.get(null)) if (value == Trace.INSTANCE.property(site)) found = true;
        check(found);
    }
    private static void metadata(Class<?> owner, boolean member) {
        Metadata metadata = owner.getAnnotation(Metadata.class);
        check(metadata != null);
        var parsed = member ? JvmProtoBufUtil.readClassDataFrom(metadata.d1(), metadata.d2()) : null;
        var packageData = member ? null : JvmProtoBufUtil.readPackageDataFrom(metadata.d1(), metadata.d2());
        var names = member ? parsed.getFirst() : packageData.getFirst();
        var properties = member ? parsed.getSecond().getExtension(JvmProtoBuf.classLocalVariable) : packageData.getSecond().getExtension(JvmProtoBuf.packageLocalVariable);
        var table = new TypeTable(member ? parsed.getSecond().getTypeTable() : packageData.getSecond().getTypeTable());
        HashSet<String> records = new HashSet<>();
        for (ProtoBuf.Property property : properties) {
            check(Flags.VISIBILITY.get(property.getFlags()).name().equals("LOCAL"));
            check(Flags.IS_DELEGATED.get(property.getFlags()));
            check(!property.hasExtension(JvmProtoBuf.propertySignature));
            ProtoBuf.Type type = property.hasReturnType() ? property.getReturnType() : table.get(property.getReturnTypeId());
            String record = names.getString(property.getName()) + ":" + names.getQualifiedClassName(type.getClassName()) + (type.getNullable() ? "?" : "") + ":" + Flags.IS_VAR.get(property.getFlags());
            records.add(record);
        }
        for (String expected : member ? new String[]{"inside:kotlin/Int:true"} : new String[]{"initial:kotlin/Int:false", "fixed:kotlin/Int:false", "counter:kotlin/Int:true", "provided:kotlin/Int:true", "extension:kotlin/Int:true", "shared:kotlin/Int:true", "value:kotlin/Int:false", "value:kotlin/Int:true", "text:kotlin/String?:false", "updated:kotlin/Int:true"}) {
            if (!records.contains(expected)) throw new AssertionError(records);
        }
    }
    public static void main(String[] args) throws Exception {
        Caller.exercise();
        check(SourceResultCell.class.getMethod("getValue", Object.class, KProperty.class).getReturnType() == int.class);
        check(SourceResultCell.class.getMethod("setValue", Object.class, KProperty.class, int.class).getReturnType() == int.class);
        cache(ConsumerKt.class, "shared");
        cache(Host.class, "member");
        cache(ExtensionHost.class, "lexical");
        references("source", "sourceValue", "kotlin.Int", true);
        references("java", "javaValue", "kotlin.Int", true);
        references("function", "local", "kotlin.Int", false);
        references("lambda", "lambda", "kotlin.Int", true);
        references("init", "initial", "kotlin.Int", false);
        references("fixed", "fixed", "kotlin.Int", false);
        references("counter", "counter", "kotlin.Int", true);
        references("provided", "provided", "kotlin.Int", true);
        references("extension", "extension", "kotlin.Int", true);
        references("shared", "shared", "kotlin.Int", true);
        references("outer", "value", "kotlin.Int", true);
        references("inner", "value", "kotlin.Int", false);
        references("nullable", "text", "kotlin.String?", false);
        references("updates", "updated", "kotlin.Int", true);
        references("lexical", "scoped", "kotlin.Int", true);
        references("classInit", "staged", "kotlin.Int", false);
        references("member", "inside", "kotlin.Int", true);
        metadata(ConsumerKt.class, false);
        metadata(Host.class, true);
        System.out.println("local-delegates-metadata-ok");
    }
}
