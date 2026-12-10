using System;
using System.IO;
using System.Text;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;
using Sims3.Collections;

internal static class Tests
{
    private static void Main()
    {
        OrdersValuesAndKeepsEqualPrioritiesStable();
        MovesOnlyTheLegacyTypeReference();
        InvokesRedirectedMemberReferences();
        var unrelated = CreateFixture(false);
        Check(ReferenceEquals(AssemblyRewriter.Rewrite(unrelated), unrelated), "unaffected image");
        Check(AssemblyRewriter.RegisterDependency(unrelated), "first registered dependency");
        Check(!AssemblyRewriter.RegisterDependency(unrelated), "duplicate dependency identity");
        Check(AssemblyRewriter.ClearDependencies(), "release dependency metadata");
        Check(AssemblyRewriter.RegisterDependency(unrelated), "register dependency again after clearing");
        AssemblyRewriter.ClearDependencies();
    }

    private static void OrdersValuesAndKeepsEqualPrioritiesStable()
    {
        var queue = new PriorityQueue();
        queue.Add(long.MaxValue, "last");
        queue.Add(7, "first tie");
        queue.Add(long.MinValue, "first");
        queue.Add(7, "second tie");

        Check(queue.Count == 4 && Equals(queue[0], "first"), "index order");
        Check(Equals(queue.RemoveAt(1), "first tie"), "stable removal");
        Check(queue.Count == 3 && Equals(queue[1], "second tie"), "remaining count and index");

        var iterator = queue.GetEnumerator();
        Check(iterator.MoveNext() && Equals(iterator.Current, "first"), "first enumerated item");
        Check(iterator.MoveNext() && Equals(iterator.Current, "second tie"), "second enumerated item");
        Check(iterator.MoveNext() && Equals(iterator.Current, "last"), "last enumerated item");
        Check(!iterator.MoveNext(), "iterator end");
        queue.Add(0, null);
        Check(queue[1] == null, "null values");
    }

    private static void MovesOnlyTheLegacyTypeReference()
    {
        var image = CreateFixture(true);
        var rewritten = AssemblyRewriter.Rewrite(image);
        using (var stream = new MemoryStream(rewritten))
        using (var assembly = AssemblyDefinition.ReadAssembly(stream))
        {
            var fields = assembly.MainModule.GetType("Fixture.Consumer").Fields;
            Check(fields[0].FieldType.Scope.Name == "oh-compat", "legacy type scope");
            Check(fields[1].FieldType.Scope.Name == "Other", "same-named external type scope");
            Check(fields[2].FieldType.Scope.Name == "System", "unrelated framework type scope");
        }
        Check(ReferenceEquals(AssemblyRewriter.Rewrite(rewritten), rewritten), "second rewrite");
    }

    private static byte[] CreateFixture(bool legacyReference)
    {
        var version = new Version(2, 0, 0, 0);
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("Fixture", version), "Fixture", ModuleKind.Dll))
        using (var stream = new MemoryStream())
        {
            var module = fixture.MainModule;
            var system = new AssemblyNameReference("System", version);
            var other = new AssemblyNameReference("Other", version);
            module.AssemblyReferences.Add(system);
            module.AssemblyReferences.Add(other);

            var consumer = new TypeDefinition("Fixture", "Consumer", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(consumer);
            if (legacyReference)
            {
                consumer.Fields.Add(new FieldDefinition("Legacy", FieldAttributes.Public,
                    new TypeReference("Sims3.Collections", "PriorityQueue", module, system)));
            }
            consumer.Fields.Add(new FieldDefinition("Other", FieldAttributes.Public,
                new TypeReference("Sims3.Collections", "PriorityQueue", module, other)));
            consumer.Fields.Add(new FieldDefinition("Unrelated", FieldAttributes.Public,
                new TypeReference("System", "Uri", module, system)));
            fixture.Write(stream);
            return stream.ToArray();
        }
    }

    private static void InvokesRedirectedMemberReferences()
    {
        var version = new Version(1, 0, 0, 0);
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("RedirectedCalls", version), "RedirectedCalls", ModuleKind.Dll))
        using (var stream = new MemoryStream())
        {
            var module = fixture.MainModule;
            var system = AssemblyNameReference.Parse(
                "System, Version=4.0.0.0, Culture=neutral, PublicKeyToken=b77a5c561934e089");
            module.AssemblyReferences.Add(system);
            var queue = new TypeReference("Sims3.Collections", "PriorityQueue", module, system);
            var ctor = new MethodReference(".ctor", module.TypeSystem.Void, queue) { HasThis = true };
            var add = new MethodReference("Add", module.TypeSystem.Void, queue) { HasThis = true };
            add.Parameters.Add(new ParameterDefinition(module.TypeSystem.Int64));
            add.Parameters.Add(new ParameterDefinition(module.TypeSystem.Object));
            var item = new MethodReference("get_Item", module.TypeSystem.Object, queue) { HasThis = true };
            item.Parameters.Add(new ParameterDefinition(module.TypeSystem.Int32));

            var caller = new TypeDefinition("Fixture", "Caller", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(caller);
            var run = new MethodDefinition("Run", MethodAttributes.Public | MethodAttributes.Static,
                module.TypeSystem.Object);
            caller.Methods.Add(run);
            var il = run.Body.GetILProcessor();
            il.Emit(OpCodes.Newobj, ctor);
            il.Emit(OpCodes.Dup);
            il.Emit(OpCodes.Ldc_I8, 12L);
            il.Emit(OpCodes.Ldstr, "redirected");
            il.Emit(OpCodes.Callvirt, add);
            il.Emit(OpCodes.Ldc_I4_0);
            il.Emit(OpCodes.Callvirt, item);
            il.Emit(OpCodes.Ret);

            fixture.Write(stream);
            var rewritten = AssemblyRewriter.Rewrite(stream.ToArray());
            var loaded = System.Reflection.Assembly.Load(rewritten);
            var result = loaded.GetType("Fixture.Caller").GetMethod("Run").Invoke(null, null);
            Check(Equals(result, "redirected"), "JIT resolves constructor, Add and get_Item");
            Check(AssemblyRewriter.VerifyRewrite(rewritten) == 4, "redirected TypeRef and MemberRefs");
            Check(AssemblyRewriter.VerifyDependencies(Encoding.UTF8.GetBytes("RedirectedCalls")) >= 2,
                "actual manifest reference resolution");
        }
    }

    private static void Check(bool condition, string description)
    {
        if (!condition)
            throw new InvalidOperationException("Failed check: " + description);
    }
}
