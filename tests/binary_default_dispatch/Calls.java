package dispatch.consumer;

import dispatch.library.ContractOverride;
import dispatch.library.DeferredImplementation;
import dispatch.library.LibraryKt;
import dispatch.library.Ordinary;
import dispatch.library.Override;
import kotlin.ResultKt;
import kotlin.coroutines.Continuation;
import kotlin.coroutines.CoroutineContext;
import kotlin.coroutines.EmptyCoroutineContext;
import kotlin.coroutines.intrinsics.IntrinsicsKt;

public final class Calls {
    private static void equal(Object actual, Object expected) {
        if (!expected.equals(actual)) throw new AssertionError("expected " + expected + ", got " + actual);
    }
    private static void events(long expected) {
        equal(LibraryKt.events(), expected);
        LibraryKt.reset();
    }
    private static final class Completion implements Continuation<String> {
        int calls;
        Object value;
        Throwable failure;
        public CoroutineContext getContext() { return EmptyCoroutineContext.INSTANCE; }
        public void resumeWith(Object result) {
            calls++;
            try { ResultKt.throwOnFailure(result); value = result; }
            catch (Throwable caught) { failure = caught; }
        }
    }
    public static void main(String[] args) {
        LibraryKt.reset();
        equal(ConsumerKt.facadeRenamedDefault(), 13); events(0);
        equal(ConsumerKt.facadeRenamedExplicit(), 6); events(0);
        equal(ConsumerKt.facadeDefault(), 8); events(0);
        equal(ConsumerKt.facadeExplicit(), 4); events(0);
        equal(ConsumerKt.facadeOrdinary(), 6); events(0);
        equal(ConsumerKt.facadeGenericDefault(), "seed"); events(0);
        equal(ConsumerKt.facadeGenericExplicit(), "provided"); events(0);
        equal(ConsumerKt.facadeGenericPrimitive(), 9); events(0);
        equal(ConsumerKt.facadeExtension(), "receiver:tail"); events(1);
        equal(ConsumerKt.facadeExtensionExplicit(), "receiver:provided"); events(12);
        equal(ConsumerKt.inheritedFacade("a needle here"), true); events(0);
        equal(ConsumerKt.inheritedFacade("absent"), false); events(0);
        equal(ConsumerKt.topExtension(), "receiver:top"); events(13);
        equal(ConsumerKt.inheritedClass(new Override()), "override:base:2"); events(34);
        equal(ConsumerKt.inheritedInterface(new ContractOverride()), "face-override:face:2"); events(34);
        equal(ConsumerKt.extensionDefault(), "receiver:default:2"); events(134);
        equal(ConsumerKt.extensionNamed(), "receiver:default:9"); events(123);
        equal(ConsumerKt.extensionExplicit(), "receiver:explicit:7"); events(123);
        try { ConsumerKt.extensionFailure(); throw new AssertionError("missing failure"); }
        catch (IllegalStateException failure) {
            if (failure != LibraryKt.getExpectedFailure()) throw new AssertionError("exception identity");
        }
        events(17);
        equal(ConsumerKt.classDefault(), "override:base:2"); events(134);
        equal(ConsumerKt.classNamed(), "override:base:9"); events(123);
        equal(ConsumerKt.classBranch(new Override(), true), "override:base:2"); events(34);
        equal(ConsumerKt.classBranch(new Override(), false), "override:chosen:2"); events(4);
        equal(ConsumerKt.interfaceDefault(), "face-override:face:2"); events(134);
        equal(ConsumerKt.interfaceNamed(), "face-override:face:9"); events(123);
        equal(ConsumerKt.interfaceBranch(new ContractOverride(), true), "face-override:face:2"); events(34);
        equal(ConsumerKt.interfaceBranch(new ContractOverride(), false), "face-override:chosen:2"); events(4);
        equal(ConsumerKt.extensionWide(), 11); events(912);
        equal(ConsumerKt.extensionWideExplicit(), 18); events(981);
        equal(new Initialized(new ContractOverride()).getResult(), "face-override:face:2"); events(34);
        equal(ConsumerKt.callback(new ContractOverride()).invoke(), "face-override:face:2"); events(34);
        equal(ObjectOwner.INSTANCE.read(new ContractOverride()), "face-override:face:2"); events(34);
        Ordinary target = new Ordinary();
        equal(ConsumerKt.dependentDefault(target), 56); events(12);
        equal(ConsumerKt.dependentExplicit(target), 89); events(92);
        equal(ConsumerKt.wideDefault(target), 6); events(123);
        equal(ConsumerKt.wideExplicit(target), 13); events(913);
        Completion first = new Completion();
        if (ConsumerKt.classSuspend(target, first) != IntrinsicsKt.getCOROUTINE_SUSPENDED())
            throw new AssertionError("class call did not suspend");
        equal(first.calls, 0); events(5);
        LibraryKt.finish("resumed");
        equal(first.calls, 1); equal(first.value, "class:resumed!");
        if (first.failure != null) throw new AssertionError(first.failure);
        events(0);
        Completion second = new Completion();
        if (ConsumerKt.interfaceSuspend(new DeferredImplementation(), second) != IntrinsicsKt.getCOROUTINE_SUSPENDED())
            throw new AssertionError("interface call did not suspend");
        equal(second.calls, 0); events(6);
        LibraryKt.finish("resumed");
        equal(second.calls, 1); equal(second.value, "interface:resumed?");
        if (second.failure != null) throw new AssertionError(second.failure);
        events(0);
        Completion failed = new Completion();
        if (ConsumerKt.interfaceSuspend(new DeferredImplementation(), failed) != IntrinsicsKt.getCOROUTINE_SUSPENDED())
            throw new AssertionError("failure call did not suspend");
        events(6);
        LibraryKt.fail();
        equal(failed.calls, 1);
        if (failed.failure != LibraryKt.getExpectedFailure()) throw new AssertionError("suspend exception identity");
        events(0);
        System.out.println("binary-default-dispatch-ok");
    }
}
