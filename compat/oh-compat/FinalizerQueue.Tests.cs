using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Threading;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;
using FieldAttributes = Mono.Cecil.FieldAttributes;
using MethodAttributes = Mono.Cecil.MethodAttributes;
using TypeAttributes = Mono.Cecil.TypeAttributes;

// Finalizers add to the queue from their own thread while a task empties it.
public static class FinalizerQueueTests
{
    private const int Patience = 10000;

    private sealed class Item : IDisposable
    {
        internal Action Act;
        internal int Disposed;

        public void Dispose()
        {
            ++Disposed;
            if (Act != null)
                Act();
        }
    }

    public static int Main()
    {
        byte[] patched = AssemblyRewriter.Rewrite(Fixture());
        Require(ReferenceEquals(AssemblyRewriter.Rewrite(patched), patched), "the queue is rewritten once");
        var type = Assembly.Load(patched).GetType("Sims3.SimIFace.FinalizerQueue", true);
        var enqueue = type.GetMethod("Enqueue");
        Require((enqueue.GetMethodImplementationFlags() & System.Reflection.MethodImplAttributes.Synchronized) != 0,
            "an item is added under the lock of the queue");

        AnItemAddedLateIsStillDisposed(type);
        TheLockIsFreeWhileAnItemIsDisposed(type);
        return 0;
    }

    // This thread plays an Enqueue that has read the list and is stopped before it adds.
    private static void AnItemAddedLateIsStillDisposed(Type type)
    {
        object queue = Activator.CreateInstance(type);
        var field = type.GetField("items", BindingFlags.Instance | BindingFlags.NonPublic);
        var first = new Item();
        var late = new Item();
        type.GetMethod("Enqueue").Invoke(queue, new object[] { first });
        Exception failure = null;
        var task = new Thread(() =>
        {
            try { type.GetMethod("DisposeAll").Invoke(queue, null); }
            catch (Exception error) { failure = error; }
        });
        task.IsBackground = true;
        bool waited;
        Monitor.Enter(queue);
        try
        {
            var seen = (LinkedList<IDisposable>)field.GetValue(queue);
            task.Start();
            Require(SpinWait.SpinUntil(() => !ReferenceEquals(field.GetValue(queue), seen), Patience),
                "the task takes the list away");
            waited = !task.Join(200);
            seen.AddLast(late);
        }
        finally
        {
            Monitor.Exit(queue);
        }
        Require(task.Join(Patience), "the task ends once the item is added");
        Require(waited && failure == null, "the walk waits for an Enqueue that has begun");
        Require(first.Disposed == 1 && late.Disposed == 1, "both items are disposed once");
    }

    private static void TheLockIsFreeWhileAnItemIsDisposed(Type type)
    {
        object queue = Activator.CreateInstance(type);
        var next = new Item();
        bool added = false;
        var item = new Item();
        item.Act = () =>
        {
            var finalizer = new Thread(() => type.GetMethod("Enqueue").Invoke(queue, new object[] { next }));
            finalizer.IsBackground = true;
            finalizer.Start();
            added = finalizer.Join(Patience);
        };
        type.GetMethod("Enqueue").Invoke(queue, new object[] { item });
        type.GetMethod("DisposeAll").Invoke(queue, null);
        Require(added, "a finalizer does not wait for the disposal of an item");
        Require(item.Disposed == 1 && next.Disposed == 0, "the new item belongs to the next pass");
        type.GetMethod("DisposeAll").Invoke(queue, null);
        Require(item.Disposed == 1 && next.Disposed == 1, "the next pass disposes it");
    }

    private static byte[] Fixture()
    {
        using (var output = new MemoryStream())
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("SimIFace", new Version(1, 0)), "SimIFace", ModuleKind.Dll))
        {
            var module = fixture.MainModule;
            var type = new TypeDefinition("Sims3.SimIFace", "FinalizerQueue", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(type);
            var list = typeof(LinkedList<IDisposable>);
            var walker = typeof(LinkedList<IDisposable>.Enumerator);
            var items = new FieldDefinition("items", FieldAttributes.Private, module.ImportReference(list));
            type.Fields.Add(items);
            Func<Type, string, Type[], MethodReference> method = (owner, name, parameters) =>
                module.ImportReference(owner.GetMethod(name, parameters));
            var create = module.ImportReference(list.GetConstructor(Type.EmptyTypes));

            var constructor = new MethodDefinition(".ctor", MethodAttributes.Public | MethodAttributes.HideBySig
                | MethodAttributes.SpecialName | MethodAttributes.RTSpecialName, module.TypeSystem.Void);
            type.Methods.Add(constructor);
            var il = constructor.Body.GetILProcessor();
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Call, module.ImportReference(typeof(object).GetConstructor(Type.EmptyTypes)));
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Newobj, create);
            il.Emit(OpCodes.Stfld, items);
            il.Emit(OpCodes.Ret);

            var enqueue = new MethodDefinition("Enqueue", MethodAttributes.Public, module.TypeSystem.Void);
            enqueue.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(IDisposable))));
            type.Methods.Add(enqueue);
            il = enqueue.Body.GetILProcessor();
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Ldfld, items);
            il.Emit(OpCodes.Ldarg_1);
            il.Emit(OpCodes.Callvirt, method(list, "AddLast", new[] { typeof(IDisposable) }));
            il.Emit(OpCodes.Pop);
            il.Emit(OpCodes.Ret);

            // Takes the list, leaves a new one and disposes what it took.
            var dispose = new MethodDefinition("DisposeAll", MethodAttributes.Public, module.TypeSystem.Void);
            dispose.Body.InitLocals = true;
            dispose.Body.Variables.Add(new VariableDefinition(items.FieldType));
            dispose.Body.Variables.Add(new VariableDefinition(module.ImportReference(walker)));
            type.Methods.Add(dispose);
            il = dispose.Body.GetILProcessor();
            var walk = il.Create(OpCodes.Ldloc_0);
            var step = il.Create(OpCodes.Ldloca_S, dispose.Body.Variables[1]);
            var end = il.Create(OpCodes.Ret);
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Ldfld, items);
            il.Emit(OpCodes.Stloc_0);
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Newobj, create);
            il.Emit(OpCodes.Stfld, items);
            il.Emit(OpCodes.Ldloc_0);
            il.Emit(OpCodes.Brtrue, walk);
            il.Emit(OpCodes.Ret);
            il.Append(walk);
            il.Emit(OpCodes.Callvirt, method(list, "GetEnumerator", Type.EmptyTypes));
            il.Emit(OpCodes.Stloc_1);
            il.Append(step);
            il.Emit(OpCodes.Call, method(walker, "MoveNext", Type.EmptyTypes));
            il.Emit(OpCodes.Brfalse, end);
            il.Emit(OpCodes.Ldloca_S, dispose.Body.Variables[1]);
            il.Emit(OpCodes.Call, module.ImportReference(walker.GetProperty("Current").GetGetMethod()));
            il.Emit(OpCodes.Callvirt, method(typeof(IDisposable), "Dispose", Type.EmptyTypes));
            il.Emit(OpCodes.Br, step);
            il.Append(end);
            fixture.Write(output);
            return output.ToArray();
        }
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
