package localholders;

import java.util.ArrayList;
import java.util.Collections;
import kotlin.Metadata;
import org.jetbrains.kotlin.metadata.ProtoBuf;
import org.jetbrains.kotlin.metadata.deserialization.Flags;
import org.jetbrains.kotlin.metadata.deserialization.TypeTable;
import org.jetbrains.kotlin.metadata.jvm.deserialization.JvmNameResolver;
import org.jetbrains.kotlin.metadata.jvm.deserialization.JvmProtoBufUtil;

public final class MetadataCheck {
    private static String type(ProtoBuf.Type type, JvmNameResolver names) {
        if (!type.hasClassName() || type.getArgumentCount() != 0) throw new AssertionError(type);
        return names.getQualifiedClassName(type.getClassName()) + (type.getNullable() ? "?" : "");
    }
    private static void check(Object value, String parameters, String properties) {
        Metadata metadata = value.getClass().getAnnotation(Metadata.class);
        if (metadata == null || metadata.k() != 1) throw new AssertionError("missing class metadata");
        var decoded = JvmProtoBufUtil.readClassDataFrom(metadata.d1(), metadata.d2());
        var names = decoded.getFirst();
        var declaration = decoded.getSecond();
        var table = new TypeTable(declaration.getTypeTable());
        if (!Flags.VISIBILITY.get(declaration.getFlags()).name().equals("LOCAL")) throw new AssertionError("local visibility");
        if (!Flags.MODALITY.get(declaration.getFlags()).name().equals("FINAL")) throw new AssertionError("final modality");
        if (Flags.IS_INNER.get(declaration.getFlags())) throw new AssertionError("local class became inner");
        if (!names.isLocalClassName(declaration.getFqName())) throw new AssertionError("nonlocal class id");
        if (declaration.getConstructorCount() != 1) throw new AssertionError("constructor metadata");
        ProtoBuf.Constructor constructor = declaration.getConstructor(0);
        if (!Flags.VISIBILITY.get(constructor.getFlags()).name().equals("PUBLIC")) throw new AssertionError("constructor visibility");
        ArrayList<String> actual = new ArrayList<>();
        for (ProtoBuf.ValueParameter parameter : constructor.getValueParameterList()) {
            ProtoBuf.Type parameterType = parameter.hasType() ? parameter.getType() : table.get(parameter.getTypeId());
            actual.add(names.getString(parameter.getName()) + ":" + type(parameterType, names));
        }
        if (!String.join(",", actual).equals(parameters)) throw new AssertionError(actual);
        actual.clear();
        for (ProtoBuf.Property property : declaration.getPropertyList()) {
            ProtoBuf.Type propertyType = property.hasReturnType() ? property.getReturnType() : table.get(property.getReturnTypeId());
            actual.add(names.getString(property.getName()) + ":" + type(propertyType, names) + ":" + Flags.IS_VAR.get(property.getFlags()));
        }
        Collections.sort(actual);
        if (!String.join(",", actual).equals(properties)) throw new AssertionError(actual);
    }
    public static void main(String[] args) throws Exception {
        check(SourceKt.make(1, null), "count:kotlin/Int,label:kotlin/String?", "count:kotlin/Int:false,label:kotlin/String?:true");
        check(SourceKt.second(), "text:kotlin/String", "text:kotlin/String:false");
        check(SourceKt.empty(), "", "");
        check(SourceKt.plain(1), "input:kotlin/Int", "");
        check(new Host().privateType(1), "candidate:localholders/Host.VersionCandidate", "candidate:localholders/Host.VersionCandidate:false");
        check(Host.class.getMethod("internalMake$local_holders", int.class).invoke(new Host(), 1), "count:kotlin/Int", "count:kotlin/Int:false");
        check(Host.class.getMethod("member name", long.class).invoke(new Host(), 1L), "value:kotlin/Long", "value:kotlin/Long:false");
        check(Factory.INSTANCE.make("text"), "text:kotlin/String", "text:kotlin/String:false");
        System.out.println("local-class-metadata-ok");
    }
}
