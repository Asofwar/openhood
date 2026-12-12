using System;
using System.IO;
using System.Linq;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;
using Sims3.SimIFace;

namespace Sims3.SimIFace
{
    public enum WorldEvent : uint { Other = 58, OnPortalLocked = 59 }
}

public static class RouteLockBridgeTests
{
    private delegate uint Listener(ulong lot, ulong router, ulong owner, short from, short to, bool locked);
    private delegate int Query(ulong lot, ulong router, ulong owner, ushort from, ushort to, byte locked,
        out uint result);
    private static Delegate forwarded;

    public static void ObserveImport(uint id, Delegate handler)
    {
        Check(id == (uint)WorldEvent.Other, "only other events reach the original import");
        forwarded = handler;
    }

    private static Action<WorldEvent, Delegate> RewriteRegistration()
    {
        const string entry = "World_RegisterCallbackDelegateImpl";
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore", ModuleKind.Dll))
        using (var output = new MemoryStream())
        {
            var module = fixture.MainModule;
            var native = new ModuleReference("Unrelated.dll");
            module.ModuleReferences.Add(native);
            var world = new TypeDefinition("ScriptCore", "World", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(world);
            var import = new MethodDefinition(entry, MethodAttributes.Private | MethodAttributes.Static
                | MethodAttributes.PInvokeImpl, module.TypeSystem.Void);
            import.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvWinapi, entry, native);
            import.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt32));
            import.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(Delegate))));
            world.Methods.Add(import);
            var wrapper = new MethodDefinition("RegisterCallbackDelegate", MethodAttributes.Public,
                module.TypeSystem.Void);
            wrapper.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(WorldEvent))));
            wrapper.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(Delegate))));
            world.Methods.Add(wrapper);
            var il = wrapper.Body.GetILProcessor();
            il.Emit(OpCodes.Ldarg_1);
            il.Emit(OpCodes.Ldarg_2);
            il.Emit(OpCodes.Call, import);
            il.Emit(OpCodes.Ret);
            fixture.Write(output);
            var unrelated = output.ToArray();
            Check(ReferenceEquals(unrelated, AssemblyRewriter.Rewrite(unrelated)), "unrelated library");
            native.Name = "Sims3Common.dll";
            output.SetLength(0);
            fixture.Write(output);
            var original = output.ToArray();
            var patched = AssemblyRewriter.Rewrite(original);
            Check(!ReferenceEquals(patched, original), "portal event is redirected");
            Check(ReferenceEquals(patched, AssemblyRewriter.Rewrite(patched)), "redirect applied once");
            using (var rewritten = AssemblyDefinition.ReadAssembly(new MemoryStream(patched)))
            using (var executable = new MemoryStream())
            {
                // Observe the remaining native call without loading a game library.
                module = rewritten.MainModule;
                world = module.GetType("ScriptCore.World");
                var call = world.Methods.Single(m => m.Name == wrapper.Name).Body.Instructions
                    .Single(i => i.OpCode == OpCodes.Call && ((MethodReference)i.Operand).Name == entry);
                call.Operand = module.ImportReference(typeof(RouteLockBridgeTests).GetMethod("ObserveImport"));
                rewritten.Write(executable);
                var type = System.Reflection.Assembly.Load(executable.ToArray()).GetType(world.FullName);
                var instance = System.Runtime.Serialization.FormatterServices.GetUninitializedObject(type);
                return (Action<WorldEvent, Delegate>)Delegate.CreateDelegate(typeof(Action<WorldEvent, Delegate>),
                    instance, type.GetMethod(wrapper.Name));
            }
        }
    }

    private static void Main()
    {
        var register = RewriteRegistration();
        var query = (Query)Delegate.CreateDelegate(typeof(Query), typeof(RouteLockBridge).GetMethod(
            "QueryPortalLocked", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static));
        uint result;
        Check(query(1, 2, 3, 4, 5, 0, out result) == 0 && result == 0, "missing listener");
        int calls = 0;
        const ulong lotId = 0xf100000012345678UL;
        Listener first = (lot, router, owner, from, to, locked) =>
        {
            Check(lot == lotId && router == lotId + 1 && owner == lotId + 2, "object IDs");
            Check(from == -1 && to == short.MinValue && locked, "signed rooms and initial lock");
            calls++;
            return 1;
        };
        Listener last = delegate { return uint.MaxValue; };
        register(WorldEvent.OnPortalLocked, first + last);
        register(WorldEvent.Other, first);
        Check(ReferenceEquals(forwarded, first), "unrelated registration forwarded unchanged");
        GC.Collect();
        Check(query(lotId, lotId + 1, lotId + 2, 65535, 32768, 1, out result) == 1
            && calls == 1 && result == uint.MaxValue, "all subscribers run and the last result survives");
        Listener zero = (lot, router, owner, from, to, locked) => locked ? 2u : 0u;
        register(WorldEvent.OnPortalLocked, zero);
        Check(query(1, 2, 3, 4, 5, 0, out result) == 1 && result == 0, "zero is a valid response");
        Check(query(1, 2, 3, 4, 5, 2, out result) == 0 && result == 0, "invalid initial lock");
        register(WorldEvent.OnPortalLocked, (Listener)delegate { throw new InvalidOperationException("fixture"); });
        var stderr = Console.Error;
        using (var report = new StringWriter())
        {
            Console.SetError(report);
            try
            {
                Check(query(1, 2, 3, 4, 5, 1, out result) == 0 && result == 0, "script error stays inside ABI");
                Check(report.ToString().Contains("fixture"), "script error reported");
            }
            finally { Console.SetError(stderr); }
        }
        Listener remove = delegate { register(WorldEvent.OnPortalLocked, null); return 3; };
        register(WorldEvent.OnPortalLocked, remove);
        Check(query(1, 2, 3, 4, 5, 1, out result) == 1 && result == 3, "active listener can unsubscribe");
        Check(query(1, 2, 3, 4, 5, 1, out result) == 0 && result == 0, "last subscriber removed");
    }

    private static void Check(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
