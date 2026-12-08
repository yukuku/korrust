public final class ConsumerCalls {
    public static void main(String[] args) {
        if (!"exported".equals(builderinference.consumer.ConsumerKt.consume())) throw new AssertionError();
        System.out.println("builder-consumer-ok");
    }
}
