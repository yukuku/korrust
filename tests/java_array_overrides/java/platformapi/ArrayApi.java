package platformapi;
import org.jetbrains.annotations.NotNull;
import org.jetbrains.annotations.Nullable;
public abstract class ArrayApi {
    public abstract String[] read(String[] values);
    public abstract String[][] nested(String[][] values);
    @Nullable public abstract String[] optional(@Nullable String[] values);
    @NotNull public abstract String[] required(@NotNull String[] values);
}
