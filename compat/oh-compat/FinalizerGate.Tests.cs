using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Threading;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;
using MethodAttributes = Mono.Cecil.MethodAttributes;
using TypeAttributes = Mono.Cecil.TypeAttributes;

// Finalizers of the game wait for the thread of the simulation, those of other assemblies do not.
public static class FinalizerGateTests
{
    private static readonly List<string> ran = new List<string>();
    private static readonly List<int> threads = new List<int>();
    private static readonly List<string> failures = new List<string>();
    private static bool again;

    // The finalizers of the fixture call this.
    public static void Ran(object owner, string name)
    {
        lock (ran)
        {
            ran.Add(name);
            threads.Add(Thread.CurrentThread.ManagedThreadId);
        }
        if (name == "Derived" && again)
        {
            again = false;
            GC.ReRegisterForFinalize(owner);
        }
        if (name == "Faulty")
            throw new InvalidOperationException("faulty");
    }

    public static int Main()
    {
        byte[] patched = AssemblyRewriter.Rewrite(Fixture("UI"));
        Require(ReferenceEquals(AssemblyRewriter.Rewrite(patched), patched), "a finalizer is rewritten once");
        byte[] foreign = Fixture("SomeMod");
        Require(ReferenceEquals(AssemblyRewriter.Rewrite(foreign), foreign), "other assemblies stay as they are");
        var game = Assembly.Load(patched);

        Collect(game.GetType("Derived", true), 1);
        Expect("no finalizer runs beside the simulation");
        Drain();
        Expect("a finalizer and its base run once, in order", "Derived", "Base");
        Drain();
        Expect("nothing runs twice");

        Collect(game.GetType("Faulty", true), 1);
        Collect(game.GetType("Base", true), 1);
        Drain();
        Expect("an error does not stop the next finalizer", "Faulty", "Base");
        Require(failures.SequenceEqual(new[] { "Faulty: faulty" }), "the error is passed on with its object");

        Collect(game.GetType("Generic", true).MakeGenericType(typeof(string)), 1);
        Expect("a generic class waits too");
        Drain();
        Expect("its finalizer runs once", "Generic");

        again = true;
        Collect(game.GetType("Derived", true), 1);
        Drain();
        Expect("the first round", "Derived", "Base");
        Collect(null, 0);
        Expect("the second round waits too");
        Drain();
        Expect("an object that registers again is finalized again", "Derived", "Base");

        // A class of a mod runs its own finalizer at once. Only the part of the game waits.
        AppDomain.CurrentDomain.AssemblyResolve += (sender, wanted) =>
            new AssemblyName(wanted.Name).Name == "UI" ? game : null;
        Collect(Assembly.Load(AssemblyRewriter.Rewrite(ModFixture())).GetType("Mod", true), 1);
        Expect("the finalizer of the mod runs", "Mod");
        Drain();
        Expect("the finalizer of the mod does not run twice", "Base");
        return 0;
    }

    private static void Drain()
    {
        int before;
        lock (ran)
            before = threads.Count;
        FinalizerGate.Drain((owner, error) => failures.Add(owner.GetType().Name + ": " + error.Message));
        lock (ran)
            Require(threads.Skip(before).All(id => id == Thread.CurrentThread.ManagedThreadId),
                "a finalizer runs on the thread that empties the queue");
    }

    private static void Collect(Type type, int count)
    {
        // The object is made on a thread that has ended, so no stack still holds it.
        var maker = new Thread(() => Make(type, count));
        maker.Start();
        maker.Join();
        GC.Collect();
        GC.WaitForPendingFinalizers();
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static void Make(Type type, int count)
    {
        for (int index = 0; index < count; ++index)
            Activator.CreateInstance(type);
    }

    private static void Expect(string rule, params string[] names)
    {
        lock (ran)
        {
            Require(ran.SequenceEqual(names), rule + ", ran: " + string.Join(" ", ran.ToArray()));
            ran.Clear();
            threads.Clear();
        }
    }

    private static byte[] Fixture(string name)
    {
        return Build(name, module =>
        {
            var root = AddClass(module, "Base", module.TypeSystem.Object,
                module.ImportReference(typeof(object).GetConstructor(Type.EmptyTypes)), ObjectFinalize(module));
            var finalize = root.Methods.Single(method => method.Name == "Finalize");
            var create = root.Methods.Single(method => method.IsConstructor);
            AddClass(module, "Derived", root, create, finalize);
            foreach (string other in new[] { "Faulty", "Generic" })
                AddClass(module, other, module.TypeSystem.Object,
                    module.ImportReference(typeof(object).GetConstructor(Type.EmptyTypes)), ObjectFinalize(module));
            var generic = module.GetType("Generic");
            generic.GenericParameters.Add(new GenericParameter("T", generic));
        });
    }

    private static byte[] ModFixture()
    {
        return Build("SomeMod", module =>
        {
            var game = new AssemblyNameReference("UI", new Version(1, 0));
            module.AssemblyReferences.Add(game);
            var root = new TypeReference(string.Empty, "Base", module, game);
            Func<string, MethodReference> member = name =>
                new MethodReference(name, module.TypeSystem.Void, root) { HasThis = true };
            AddClass(module, "Mod", root, member(".ctor"), member("Finalize"));
        });
    }

    private static MethodReference ObjectFinalize(ModuleDefinition module)
    {
        return module.ImportReference(typeof(object).GetMethod("Finalize", BindingFlags.Instance | BindingFlags.NonPublic));
    }

    private static byte[] Build(string name, Action<ModuleDefinition> fill)
    {
        using (var output = new MemoryStream())
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition(name, new Version(1, 0)), name, ModuleKind.Dll))
        {
            fill(fixture.MainModule);
            fixture.Write(output);
            return output.ToArray();
        }
    }

    // ~Name() { Ran(this, "Name"); } as a compiler writes it, with the base call in a finally.
    private static TypeDefinition AddClass(ModuleDefinition module, string name, TypeReference root,
        MethodReference rootConstructor, MethodReference rootFinalize)
    {
        var type = new TypeDefinition(string.Empty, name, TypeAttributes.Public, root);
        module.Types.Add(type);
        var constructor = new MethodDefinition(".ctor", MethodAttributes.Public | MethodAttributes.HideBySig
            | MethodAttributes.SpecialName | MethodAttributes.RTSpecialName, module.TypeSystem.Void);
        type.Methods.Add(constructor);
        var il = constructor.Body.GetILProcessor();
        il.Emit(OpCodes.Ldarg_0);
        il.Emit(OpCodes.Call, rootConstructor);
        il.Emit(OpCodes.Ret);

        var finalize = new MethodDefinition("Finalize", MethodAttributes.Family | MethodAttributes.HideBySig
            | MethodAttributes.Virtual, module.TypeSystem.Void);
        type.Methods.Add(finalize);
        il = finalize.Body.GetILProcessor();
        var end = il.Create(OpCodes.Ret);
        var cleanup = il.Create(OpCodes.Ldarg_0);
        var start = il.Create(OpCodes.Ldarg_0);
        il.Append(start);
        il.Emit(OpCodes.Ldstr, name);
        il.Emit(OpCodes.Call, module.ImportReference(typeof(FinalizerGateTests).GetMethod("Ran")));
        il.Emit(OpCodes.Leave, end);
        il.Append(cleanup);
        il.Emit(OpCodes.Call, rootFinalize);
        il.Emit(OpCodes.Endfinally);
        il.Append(end);
        finalize.Body.ExceptionHandlers.Add(new ExceptionHandler(ExceptionHandlerType.Finally)
        {
            TryStart = start, TryEnd = cleanup, HandlerStart = cleanup, HandlerEnd = end
        });
        return type;
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
