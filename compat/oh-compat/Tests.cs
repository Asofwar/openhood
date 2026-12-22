using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;
using Sims3.Collections;

internal static class Tests
{
    private static void Main(string[] args)
    {
        if (args.Length == 1 && args[0] == "--native-frame-wait")
        {
            FrameWaitReportsMissingProducer();
            RegisteredFrameDeliversItsTaskResult();
            DetailedLotWaitRunsOnWorldPasses();
            SceneReadinessWaitRegistersOnTheNextPass();
            return;
        }
        OrdersValuesAndKeepsEqualPrioritiesStable();
        MovesOnlyTheLegacyTypeReference();
        InvokesRedirectedMemberReferences();
        InvokesRedirectedReflection();
        UsesScalarFieldLookupOnlyInReader();
        ListsSavedFieldsOfEveryBaseClass();
        RestoresInheritedSavedFields();
        RefusesScriptCoreWithoutTheSavedFieldCalls();
        ChecksumsNormalizedCil();
        ResolvesCapturedDispatch();
        UsesChecksumOnlyInSavedTaskReader();
        RepairsBothObjectCreationReturnStacks();
        RedirectsOnlyCountedLockKeyImports();
        RedirectsTheFootprintEnableImport();
        FootprintOutputsKeepAbsentAndEmptyArraysDistinct();
        PlacementArraysPreserveEachReferenceSeparately();
        ForwardsOriginalFrameCallback();
        var unrelated = CreateFixture(false);
        Check(ReferenceEquals(AssemblyRewriter.Rewrite(unrelated), unrelated), "unaffected image");
        Check(AssemblyRewriter.RegisterDependency(unrelated), "first registered dependency");
        Check(!AssemblyRewriter.RegisterDependency(unrelated), "duplicate dependency identity");
        Check(AssemblyRewriter.ClearDependencies(), "release dependency metadata");
        Check(AssemblyRewriter.RegisterDependency(unrelated), "register dependency again after clearing");
        AssemblyRewriter.ClearDependencies();
    }

    private static void FrameWaitReportsMissingProducer()
    {
        const ulong id = 192;
        bool called = false;
        ManagedTaskBridge.Start(id, delegate
        {
            Action<ulong, object, int, bool> callback = (caller, value, type, reset) =>
            {
                Check(caller == id && value is bool && !(bool)value && type == 4 && !reset,
                    "declined frame registration returns boxed false for the running task");
                called = true;
            };
            ManagedTaskBridge.WaitForFrameEvaluation(callback);
        });
        Check(ManagedTaskBridge.AdvanceTo(0) == 1 && called, "declined request completes synchronously");
    }

    private static void ForwardsOriginalFrameCallback()
    {
        using (var output = new MemoryStream())
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore", ModuleKind.Dll))
        {
            var module = fixture.MainModule;
            var target = new ModuleReference("Sims3Common");
            module.ModuleReferences.Add(target);
            var type = new TypeDefinition("ScriptCore", "GameUtils", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(type);
            const string entry = "GameUtils_WaitForFrameEvaluation";
            var import = new MethodDefinition(entry, MethodAttributes.Private | MethodAttributes.Static
                | MethodAttributes.PInvokeImpl, module.TypeSystem.Void);
            import.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvWinapi, entry, target);
            import.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(Delegate))));
            type.Methods.Add(import);
            var field = new FieldDefinition("callback", FieldAttributes.Public, module.ImportReference(typeof(Delegate)));
            type.Fields.Add(field);
            var wrapper = new MethodDefinition("WaitForFrameEvaluation", MethodAttributes.Public, module.TypeSystem.Void);
            type.Methods.Add(wrapper);
            var il = wrapper.Body.GetILProcessor();
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Ldfld, field);
            il.Emit(OpCodes.Call, import);
            il.Emit(OpCodes.Ret);
            fixture.Write(output);
            var patched = AssemblyRewriter.Rewrite(output.ToArray());
            using (var image = new MemoryStream(patched))
            using (var rewritten = AssemblyDefinition.ReadAssembly(image))
            {
                var body = rewritten.MainModule.GetType("ScriptCore.GameUtils").Methods[1].Body.Instructions;
                Check(body.Count == 4 && body[2].OpCode == OpCodes.Call
                    && ((MethodReference)body[2].Operand).DeclaringType.FullName == typeof(ManagedTaskBridge).FullName
                    && ((MethodReference)body[2].Operand).Name == "WaitForFrameEvaluation",
                    "forward the original callback exactly once");
            }
            Check(ReferenceEquals(AssemblyRewriter.Rewrite(patched), patched), "headless frame wait patched once");
        }
    }

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate ulong ProduceFrame(ulong lot);

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate int DetailStatus(ulong lot, uint flags);

    [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_saved_set_lot_detail_status", ExactSpelling = true)]
    private static extern int SetDetailMonitor(DetailStatus monitor);

    private static void DetailedLotWaitRunsOnWorldPasses()
    {
        const ulong lotId = 73;
        const uint flags = 0x1000000;
        int query = 0;
        int callbacks = 0;
        DetailStatus monitor = (lot, selectors) =>
        {
            if (lot != lotId || selectors != flags)
                return 4;
            return ++query == 1 ? 2 : 3;
        };
        Check(SetDetailMonitor(monitor) == 1, "attach world lot monitor");
        try
        {
            ManagedTaskBridge.Start(194, delegate
            {
                Action<ulong, object, int, bool> complete = (id, value, type, reset) =>
                {
                    Check(id == 194 && value is bool && (bool)value && type == 4 && !reset,
                        "detailed-lot result for its original task");
                    callbacks++;
                };
                ManagedTaskBridge.WaitForDetailedLots(complete, lotId, flags);
            });
            Check(ManagedTaskBridge.AdvanceTo(0) == 1 && query == 0, "registration suspends before first world pass");
            Check(ManagedTaskBridge.AdvanceTo(0) == 1 && query == 1 && callbacks == 0,
                "pending detail leaves the callback untouched");
            Check(ManagedTaskBridge.AdvanceTo(0) == 1 && query == 2 && callbacks == 1,
                "completed detail resumes without advancing the clock");
        }
        finally
        {
            Check(SetDetailMonitor(null) == 1, "release world lot monitor");
            GC.KeepAlive(monitor);
        }
        ManagedTaskBridge.Start(195, delegate
        {
            Action<ulong, object, int, bool> absent = (id, value, type, reset) =>
            {
                Check(id == 195 && value is bool && !(bool)value && type == 4 && !reset,
                    "missing world manager delivers boxed false");
                callbacks++;
            };
            ManagedTaskBridge.WaitForDetailedLots(absent, 0, 0);
        });
        Check(ManagedTaskBridge.AdvanceTo(0) == 1 && callbacks == 1, "world query starts in a new pass");
        Check(ManagedTaskBridge.AdvanceTo(0) == 1 && callbacks == 2, "world manager absence reported");
    }

    private static void SceneReadinessWaitRegistersOnTheNextPass()
    {
        int callbacks = 0;
        ManagedTaskBridge.Start(196, delegate
        {
            Action<ulong, object, int, bool> ready = (id, value, type, reset) =>
            {
                Check(id == 196 && value is bool && (bool)value && type == 4 && !reset,
                    "scene readiness delivers boxed true to its task");
                callbacks++;
            };
            ManagedTaskBridge.WaitForSceneReadiness(0x00200000, ready);
        });
        Check(ManagedTaskBridge.AdvanceTo(0) == 1 && callbacks == 0, "scene wait registers on the next message pass");
        Check(ManagedTaskBridge.AdvanceTo(0) == 1 && callbacks == 0, "renderer polls the registered scene wait");
        Check(ManagedTaskBridge.AdvanceTo(0) == 1 && callbacks == 1, "scene without building Sims is ready");
    }

    [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_saved_set_frame_producer", ExactSpelling = true)]
    private static extern int SetFrameProducer(ProduceFrame producer);

    private static void RegisteredFrameDeliversItsTaskResult()
    {
        const ulong lotId = 73;
        const ulong task = 193;
        var method = typeof(ManagedTaskBridge).GetMethod("WaitForSelectedFrame",
            System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static);
        var wait = (Action<Delegate, ulong>)Delegate.CreateDelegate(typeof(Action<Delegate, ulong>), method);
        using (var release = new ManualResetEvent(false))
        using (var returned = new ManualResetEvent(false))
        {
            ProduceFrame producer = lot => lot == lotId && release.WaitOne(5000) ? 7UL : 0UL;
            Check(SetFrameProducer(producer) == 1, "register frame producer");
            try
            {
                ManagedTaskBridge.Start(task, delegate
                {
                    Action<ulong, object, int, bool> callback = (id, value, type, reset) =>
                    {
                        Check(id == task && value is bool && (bool)value && type == 4 && !reset,
                            "completed GPU request delivers true for the original task");
                        returned.Set();
                    };
                    wait(callback, lotId);
                });
                Check(ManagedTaskBridge.AdvanceTo(0) == 1 && !ManagedTaskBridge.Wake(task),
                    "renderer releases its permit and owns completion");
                Check(!returned.WaitOne(0), "no result before producer completion");
                release.Set();
                var timeout = System.Diagnostics.Stopwatch.StartNew();
                while (!returned.WaitOne(0) && timeout.ElapsedMilliseconds < 5000)
                {
                    ManagedTaskBridge.AdvanceTo(0);
                    Thread.Yield();
                }
                Check(returned.WaitOne(0), "completed renderer request resumes at the same tick");
            }
            finally
            {
                release.Set();
                Check(SetFrameProducer(null) == 1, "release frame producer");
                GC.KeepAlive(producer);
            }
        }
    }

    private static void RedirectsOnlyCountedLockKeyImports()
    {
        using (var output = new MemoryStream())
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore", ModuleKind.Dll))
        {
            var module = fixture.MainModule;
            var target = new ModuleReference("Sims3Common");
            module.ModuleReferences.Add(target);
            foreach (string typeName in new[] { "Route", "RouteManager" })
            {
                bool route = typeName == "Route";
                var type = new TypeDefinition("ScriptCore", typeName, TypeAttributes.Public, module.TypeSystem.Object);
                module.Types.Add(type);
                string wrapperName = route ? "SetLockKeys" : "FootprintSetLockKeys";
                string nativeName = typeName + "_" + wrapperName;
                var import = new MethodDefinition(nativeName, MethodAttributes.Private | MethodAttributes.Static
                    | MethodAttributes.PInvokeImpl, module.TypeSystem.Void);
                import.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvWinapi, nativeName, target);
                type.Methods.Add(import);
                if (!route)
                    import.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt64));
                import.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt32));
                var array = new ParameterDefinition(new ArrayType(module.TypeSystem.UInt64));
                array.MarshalInfo = new SafeArrayMarshalInfo { ElementType = route ? VariantType.UI8 : VariantType.I8 };
                import.Parameters.Add(array);

                var wrapper = new MethodDefinition(wrapperName, MethodAttributes.Public | MethodAttributes.Static,
                    module.TypeSystem.Void);
                type.Methods.Add(wrapper);
                var il = wrapper.Body.GetILProcessor();
                foreach (var parameter in import.Parameters)
                {
                    var argument = new ParameterDefinition(parameter.ParameterType);
                    wrapper.Parameters.Add(argument);
                    il.Emit(OpCodes.Ldarg, argument);
                }
                il.Emit(OpCodes.Call, import);
                il.Emit(OpCodes.Ret);
            }
            fixture.Write(output);
            using (var image = new MemoryStream(AssemblyRewriter.Rewrite(output.ToArray())))
            using (var rewritten = AssemblyDefinition.ReadAssembly(image))
            {
                foreach (string typeName in new[] { "Route", "RouteManager" })
                {
                    var wrapper = rewritten.MainModule.GetType("ScriptCore." + typeName).Methods[1];
                    var call = wrapper.Body.Instructions[wrapper.Body.Instructions.Count - 2];
                    var destination = ((MethodReference)call.Operand).DeclaringType.FullName;
                    Check(destination == (typeName == "Route" ? typeof(RouteLockBridge).FullName
                        : "ScriptCore.RouteManager"), "lock array call must match the unsigned 64-bit SAFEARRAY ABI");
                }
            }
        }
    }

    private static void PlacementArraysPreserveEachReferenceSeparately()
    {
        ulong[] types = new ulong[] { 3 };
        ulong[] data = new ulong[] { 7 };
        IntPtr block = Marshal.AllocCoTaskMem(12);
        Marshal.WriteInt32(block, 2);
        Marshal.WriteInt64(block, 4, unchecked((long)0xfedcba9876543210UL));
        SlotNamesMarshaler.AdoptPlacementValues(ref types, block);
        SlotNamesMarshaler.AdoptPlacementValues(ref data, IntPtr.Zero);
        Check(types.Length == 1 && types[0] == 0xfedcba9876543210UL, "untruncated placement output");
        Check(data.Length == 1 && data[0] == 7, "untouched second array");
        block = Marshal.AllocCoTaskMem(4);
        Marshal.WriteInt32(block, 0);
        SlotNamesMarshaler.AdoptPlacementValues(ref data, block);
        Check(data.Length == 0, "explicit empty placement output");
    }

    private static void FootprintOutputsKeepAbsentAndEmptyArraysDistinct()
    {
        var names = SlotNamesMarshaler.GetInstance("footprint-names");
        Check(names.MarshalNativeToManaged(IntPtr.Zero) == null, "absent footprint");
        var empty = Marshal.AllocCoTaskMem(4);
        Marshal.WriteInt32(empty, 0);
        Check(((uint[])names.MarshalNativeToManaged(empty)).Length == 0, "empty primary resource");
        int[] original = new[] { -9 };
        int[] output = original;
        SlotNamesMarshaler.AdoptIndices(ref output, IntPtr.Zero);
        Check(ReferenceEquals(original, output), "no hit preserves the reference");
        var buffer = Marshal.AllocCoTaskMem(16);
        Marshal.Copy(new[] { 3, 2, 2, 5 }, 0, buffer, 4);
        SlotNamesMarshaler.AdoptIndices(ref output, buffer);
        Check(output.Length == 3 && output[0] == 2 && output[1] == 2 && output[2] == 5,
            "one index for each polygon hit");
    }

    private static void RedirectsTheFootprintEnableImport()
    {
        using (var output = new MemoryStream())
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore", ModuleKind.Dll))
        {
            var module = fixture.MainModule;
            var target = new ModuleReference("Sims3Common");
            module.ModuleReferences.Add(target);
            var type = new TypeDefinition("ScriptCore", "World", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(type);
            var import = new MethodDefinition("World_ObjectEnableFootprint", MethodAttributes.Private
                | MethodAttributes.Static | MethodAttributes.PInvokeImpl, module.TypeSystem.Boolean);
            import.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvWinapi, import.Name, target);
            foreach (var parameterType in new[] { module.TypeSystem.UInt64, module.TypeSystem.UInt32,
                module.TypeSystem.Boolean })
                import.Parameters.Add(new ParameterDefinition(parameterType));
            type.Methods.Add(import);
            var wrapper = new MethodDefinition("ObjectEnableFootprint", MethodAttributes.Public
                | MethodAttributes.Static, module.TypeSystem.Boolean);
            type.Methods.Add(wrapper);
            var il = wrapper.Body.GetILProcessor();
            foreach (var parameter in import.Parameters)
            {
                var argument = new ParameterDefinition(parameter.ParameterType);
                wrapper.Parameters.Add(argument);
                il.Emit(OpCodes.Ldarg, argument);
            }
            il.Emit(OpCodes.Call, import);
            il.Emit(OpCodes.Ret);
            fixture.Write(output);
            using (var image = new MemoryStream(AssemblyRewriter.Rewrite(output.ToArray())))
            using (var rewritten = AssemblyDefinition.ReadAssembly(image))
            {
                var rewrittenWrapper = rewritten.MainModule.GetType("ScriptCore.World").Methods[1];
                var call = rewrittenWrapper.Body.Instructions[rewrittenWrapper.Body.Instructions.Count - 2];
                var destination = (MethodReference)call.Operand;
                Check(destination.DeclaringType.FullName == typeof(FootprintBridge).FullName
                    && destination.Name == "EnableFootprint", "footprint enable must raise the managed event");
            }
        }
    }

    private static void RepairsBothObjectCreationReturnStacks()
    {
        using (var output = new MemoryStream())
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("CreateObjectStackFixture", new Version(1, 0)),
            "CreateObjectStackFixture", ModuleKind.Dll))
        {
            var module = fixture.MainModule;
            var guid = new TypeDefinition("Fixture", "Guid", TypeAttributes.Public | TypeAttributes.Sealed,
                module.ImportReference(typeof(ValueType)));
            module.Types.Add(guid);
            var value = new FieldDefinition("Value", FieldAttributes.Public, module.TypeSystem.UInt64);
            guid.Fields.Add(value);
            var ctor = new MethodDefinition(".ctor",
                MethodAttributes.Public | MethodAttributes.SpecialName | MethodAttributes.RTSpecialName,
                module.TypeSystem.Void);
            ctor.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt64));
            guid.Methods.Add(ctor);
            var il = ctor.Body.GetILProcessor();
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Ldarg_1);
            il.Emit(OpCodes.Stfld, value);
            il.Emit(OpCodes.Ret);

            var trap = new TypeDefinition("ScriptCore", "ExceptionTrap", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(trap);
            var hook = new MethodDefinition("ProcessObjectGuid", MethodAttributes.Public | MethodAttributes.Static, guid);
            hook.Parameters.Add(new ParameterDefinition(guid));
            hook.Parameters.Add(new ParameterDefinition(module.TypeSystem.Boolean));
            trap.Methods.Add(hook);
            il = hook.Body.GetILProcessor();
            il.Emit(OpCodes.Ldarga_S, hook.Parameters[0]);
            il.Emit(OpCodes.Ldfld, value);
            il.Emit(OpCodes.Ldarg_1);
            il.Emit(OpCodes.Conv_U8);
            il.Emit(OpCodes.Add);
            il.Emit(OpCodes.Newobj, ctor);
            il.Emit(OpCodes.Ret);

            var create = new MethodDefinition("Create", MethodAttributes.Public | MethodAttributes.Static, guid);
            create.Parameters.Add(new ParameterDefinition(module.TypeSystem.Boolean));
            trap.Methods.Add(create);
            create.Body.InitLocals = true;
            var local = new VariableDefinition(guid);
            create.Body.Variables.Add(local);
            var firstAddress = Instruction.Create(OpCodes.Ldloca_S, local);
            var secondAddress = Instruction.Create(OpCodes.Ldloca_S, local);
            var firstReturn = Instruction.Create(OpCodes.Ret);
            var secondReturn = Instruction.Create(OpCodes.Ret);
            il = create.Body.GetILProcessor();
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Brfalse_S, secondAddress);
            il.Append(firstAddress);
            il.Emit(OpCodes.Ldc_I8, 11L);
            il.Emit(OpCodes.Newobj, ctor);
            il.Emit(OpCodes.Ldc_I4_1);
            il.Emit(OpCodes.Call, hook);
            il.Append(firstReturn);
            il.Append(secondAddress);
            il.Emit(OpCodes.Ldc_I8, 21L);
            il.Emit(OpCodes.Newobj, ctor);
            il.Emit(OpCodes.Ldc_I4_1);
            il.Emit(OpCodes.Call, hook);
            il.Append(secondReturn);

            var repair = typeof(AssemblyRewriter).GetMethod("RepairObjectCreationReturns",
                System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            object[] args = { create, firstAddress, firstReturn, secondAddress, secondReturn };
            Check((bool)repair.Invoke(null, args), "repair both object creation return paths");
            Check(!(bool)repair.Invoke(null, args), "object creation repair is idempotent");
            fixture.Write(output);
            var image = output.ToArray();
            Check(ReferenceEquals(image, AssemblyRewriter.Rewrite(image)), "do not rewrite an unrelated assembly");
            var managed = System.Reflection.Assembly.Load(image).GetType(trap.FullName).GetMethod("Create");
            var first = managed.Invoke(null, new object[] { true });
            var second = managed.Invoke(null, new object[] { false });
            var field = first.GetType().GetField("Value");
            Check(Equals(field.GetValue(first), 12ul) && Equals(field.GetValue(second), 22ul),
                "both installed-stack patterns preserve the hook argument and return its result");
        }
    }

    private static void ChecksumsNormalizedCil()
    {
        var checksum = typeof(AssemblyRewriter).GetMethod("TryChecksumCil",
            System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
        CheckChecksum(checksum, new byte[] { 0x72, 1, 2, 3, 4, 0x26, 0x2a }, 0x32ae937e);
        CheckChecksum(checksum, new byte[] { 0x72, 9, 8, 7, 6, 0x26, 0x2a }, 0x32ae937e);
        CheckChecksum(checksum, new byte[] { 0x20, 0x78, 0x56, 0x34, 0x12, 0x26, 0x2a }, 0xc5b8f2f8);
        CheckChecksum(checksum, new byte[] { 0xfe, 0x01, 0x2a }, 0xaeaf568d);
        CheckChecksum(checksum, new byte[] { 0x45, 2, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0x2a },
            0x91798e5a);
        CheckChecksum(checksum, new byte[] { 0x2a }, 0x050c5d1e);
        foreach (var invalid in new[]
        {
            new byte[] { 0xf0, 0x2a },
            new byte[] { 0xff, 0x2a },
            new byte[] { 0xfe },
            new byte[] { 0x72, 1, 0x2a },
            new byte[] { 0x45, 0xff, 0xff, 0xff, 0x7f, 0x2a }
        })
        {
            object[] args = { invalid, 1u };
            Check(!(bool)checksum.Invoke(null, args) && Equals(args[1], 0u), "malformed method is rejected");
        }
    }

    private static void CheckChecksum(System.Reflection.MethodInfo method, byte[] il, uint expected)
    {
        object[] args = { il, 0u };
        Check((bool)method.Invoke(null, args) && Equals(args[1], expected), "legacy checksum matches");
    }

    private interface IContinuationStep
    {
        int Advance(int ticks);
    }

    private class ContinuationStep : IContinuationStep
    {
        public int Advance(int ticks) { return ticks + 1; }
    }

    private sealed class InheritedContinuationStep : ContinuationStep { }

    private interface IVirtualStep
    {
        int Advance();
    }

    private class VirtualStep : IVirtualStep
    {
        public virtual int Advance() { return 1; }
    }

    private sealed class DerivedStep : VirtualStep
    {
        public override int Advance() { return 2; }
    }

    private static void ResolvesCapturedDispatch()
    {
        var contract = typeof(IContinuationStep).GetMethod("Advance");
        var implementation = typeof(ContinuationStep).GetMethod("Advance");
        Check(AssemblyRewriter.ResolveCilDispatch(contract, typeof(ContinuationStep), true) == implementation,
            "an interface call reaches the receiver implementation");
        Check(AssemblyRewriter.ResolveCilDispatch(contract, typeof(InheritedContinuationStep), true)
            .MethodHandle.Equals(implementation.MethodHandle),
            "an inherited implementation keeps the same runtime method");
        Check(AssemblyRewriter.ResolveCilDispatch(contract, typeof(object), true) == null,
            "an unrelated receiver is rejected");
        var slot = typeof(VirtualStep).GetMethod("Advance");
        var derived = typeof(DerivedStep).GetMethod("Advance");
        Check(AssemblyRewriter.ResolveCilDispatch(slot, typeof(DerivedStep), true) == derived,
            "a virtual call reaches the nearest override");
        Check(AssemblyRewriter.ResolveCilDispatch(slot, typeof(DerivedStep), false) == slot,
            "a direct call keeps its target");
        Check(AssemblyRewriter.ResolveCilDispatch(typeof(IVirtualStep).GetMethod("Advance"), typeof(DerivedStep), true)
            == derived, "an interface call reaches an overriding class method");
    }

    private static void UsesChecksumOnlyInSavedTaskReader()
    {
        var version = new Version(1, 0, 0, 0);
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", version), "ScriptCore", ModuleKind.Dll))
        using (var stream = new MemoryStream())
        {
            var module = fixture.MainModule;
            var control = new TypeDefinition("ScriptCore", "TaskControl", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(control);
            var original = new MethodDefinition("GetMethodChecksum", MethodAttributes.Public | MethodAttributes.Static,
                module.TypeSystem.Boolean);
            var handle = module.ImportReference(typeof(RuntimeMethodHandle));
            original.Parameters.Add(new ParameterDefinition(handle));
            original.Parameters.Add(new ParameterDefinition(new ByReferenceType(module.TypeSystem.UInt32)));
            control.Methods.Add(original);
            original.Body.GetILProcessor().Emit(OpCodes.Ldc_I4_0);
            original.Body.GetILProcessor().Emit(OpCodes.Ret);

            var tasks = new TypeDefinition("ScriptCore", "TaskStateCollection", TypeAttributes.Public,
                module.TypeSystem.Object);
            module.Types.Add(tasks);
            var entry = new TypeDefinition("", "MethodEntry", TypeAttributes.NestedPrivate | TypeAttributes.Sealed,
                module.ImportReference(typeof(ValueType)));
            tasks.NestedTypes.Add(entry);
            var entryHandle = new FieldDefinition("handle", FieldAttributes.Public, handle);
            entry.Fields.Add(entryHandle);
            var reader = new TypeReference("Sims3.SimIFace", "FastStreamReader", module, module.TypeSystem.CoreLibrary);
            var persist = new TypeReference("Sims3.SimIFace", "IPersistReader", module, module.TypeSystem.CoreLibrary);
            var methodHandle = module.ImportReference(typeof(System.Reflection.MethodBase)
                .GetProperty("MethodHandle").GetGetMethod());
            foreach (string name in new[] { "Read", "Write" })
            {
                var method = new MethodDefinition(name, MethodAttributes.Public, module.TypeSystem.Void);
                method.Parameters.Add(new ParameterDefinition(reader));
                method.Parameters.Add(new ParameterDefinition(persist));
                method.Body.InitLocals = true;
                var localEntry = new VariableDefinition(entry);
                var localMethod = new VariableDefinition(module.ImportReference(typeof(System.Reflection.MethodInfo)));
                var localChecksum = new VariableDefinition(module.TypeSystem.UInt32);
                method.Body.Variables.Add(localEntry);
                method.Body.Variables.Add(localMethod);
                method.Body.Variables.Add(localChecksum);
                var il = method.Body.GetILProcessor();
                il.Emit(OpCodes.Ldloca_S, localEntry);
                il.Emit(OpCodes.Ldloc_S, localMethod);
                il.Emit(OpCodes.Callvirt, methodHandle);
                il.Emit(OpCodes.Stfld, entryHandle);
                il.Emit(OpCodes.Ldloca_S, localEntry);
                il.Emit(OpCodes.Ldfld, entryHandle);
                il.Emit(OpCodes.Ldloca_S, localChecksum);
                il.Emit(OpCodes.Call, original);
                il.Emit(OpCodes.Pop);
                il.Emit(OpCodes.Ldloc_S, localEntry);
                il.Emit(OpCodes.Ldfld, entryHandle);
                il.Emit(OpCodes.Call, module.ImportReference(typeof(System.Reflection.MethodBase)
                    .GetMethod("GetMethodFromHandle", new[] { typeof(RuntimeMethodHandle) })));
                il.Emit(OpCodes.Pop);
                il.Emit(OpCodes.Ret);
                tasks.Methods.Add(method);
            }
            fixture.Write(stream);
            var input = stream.ToArray();
            var rewritten = AssemblyRewriter.Rewrite(input);
            Check(!ReferenceEquals(input, rewritten), "rewrote saved checksum call");
            Check(ReferenceEquals(rewritten, AssemblyRewriter.Rewrite(rewritten)), "checksum rewrite is idempotent");
            using (var assembly = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten, false)))
            {
                foreach (var method in assembly.MainModule.GetType("ScriptCore.TaskStateCollection").Methods)
                {
                    bool isSavedReader = method.Name == "Read";
                    var call = method.Body.Instructions[7];
                    var target = (MethodReference)call.Operand;
                    Check(target.Name == (isSavedReader ? "TryGetSavedMethodChecksum" : "GetMethodChecksum"),
                        "checksum call site is scoped");
                    Check(((MethodReference)method.Body.Instructions[11].Operand).Name == "MethodFromHandle",
                        "a frame's method is found without its declaring type");
                    Check(method.Body.Instructions[3].OpCode == OpCodes.Stfld, "retains initialized method handle");
                    Check(method.Body.Instructions[5].OpCode == (isSavedReader ? OpCodes.Nop : OpCodes.Ldfld),
                        "uses concrete MethodInfo for the saved call");
                }
            }
        }
    }

    private static void InvokesRedirectedReflection()
    {
        var shared = CreateReflectionFixture(true);
        var scriptCore = CreateReflectionFixture(false);
        Check(AssemblyRewriter.RegisterDependency(shared), "registered SimIFace metadata");
        var rewritten = AssemblyRewriter.Rewrite(scriptCore);
        Check(!ReferenceEquals(rewritten, scriptCore), "rewrote reflection internal calls");
        Check(ReferenceEquals(AssemblyRewriter.Rewrite(rewritten), rewritten), "reflection rewrite is idempotent");
        AssemblyRewriter.ClearDependencies();

        System.Reflection.Assembly.Load(shared);
        var reflection = System.Reflection.Assembly.Load(rewritten).GetType("ScriptCore.Reflection");
        var classify = reflection.GetMethod("Reflection_GetTypeClassification");
        Check(Equals(classify.Invoke(null, new object[] { typeof(string) }), 1u), "classification forwards type");
        Check(Equals(classify.Invoke(null, new object[] { typeof(int) }), 0u), "classification uses shared implementation");
        var assignable = reflection.GetMethod("Reflection_IsTypeAssignableFrom");
        Check(Equals(assignable.Invoke(null, new object[] { typeof(object), typeof(string) }), true),
            "assignability forwards arguments");
        Check(Equals(assignable.Invoke(null, new object[] { typeof(string), typeof(object) }), false),
            "assignability preserves argument order");
    }

    private static byte[] CreateReflectionFixture(bool shared)
    {
        string assemblyName = shared ? "SimIFace" : "ScriptCore";
        var version = new Version(1, 0, 0, 0);
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition(assemblyName, version), assemblyName, ModuleKind.Dll))
        using (var stream = new MemoryStream())
        {
            var module = fixture.MainModule;
            if (!shared)
                module.AssemblyReferences.Add(new AssemblyNameReference("SimIFace", version));
            var type = new TypeDefinition(shared ? "Sims3.SimIFace" : "ScriptCore",
                shared ? "ReflectionShared" : "Reflection", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(type);

            foreach (bool classification in new[] { true, false })
            {
                var method = new MethodDefinition(classification ? "Reflection_GetTypeClassification"
                    : "Reflection_IsTypeAssignableFrom", MethodAttributes.Public | MethodAttributes.Static,
                    classification ? module.TypeSystem.UInt32 : module.TypeSystem.Boolean);
                type.Methods.Add(method);
                method.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(Type))));
                if (!classification)
                    method.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(Type))));
                if (!shared)
                {
                    method.ImplAttributes = MethodImplAttributes.InternalCall;
                    continue;
                }
                var il = method.Body.GetILProcessor();
                il.Emit(OpCodes.Ldarg_0);
                if (!classification)
                    il.Emit(OpCodes.Ldarg_1);
                var target = classification ? typeof(Type).GetMethod("get_IsClass")
                    : typeof(Type).GetMethod("IsAssignableFrom", new[] { typeof(Type) });
                il.Emit(OpCodes.Callvirt, module.ImportReference(target));
                il.Emit(OpCodes.Ret);
            }
            fixture.Write(stream);
            return stream.ToArray();
        }
    }

    private static void UsesScalarFieldLookupOnlyInReader()
    {
        byte[] rewritten = AssemblyRewriter.Rewrite(CreateScalarFieldFixture());
        Check(ReferenceEquals(AssemblyRewriter.Rewrite(rewritten), rewritten), "field lookup rewrite is idempotent");
        using (var stream = new MemoryStream(rewritten))
        using (var fixture = AssemblyDefinition.ReadAssembly(stream))
        {
            var persisted = fixture.MainModule.GetType("ScriptCore.PersistedClass");
            var writeTarget = (MethodReference)persisted.Methods[1].Body.Instructions[2].Operand;
            Check(writeTarget.DeclaringType.FullName == "ScriptCore.PersistImports", "writer retains its native lookup");
        }

        var loaded = System.Reflection.Assembly.Load(rewritten);
        var fieldType = loaded.GetType("ScriptCore.PersistFastField");
        var readerType = loaded.GetType("Sims3.SimIFace.FastStreamReader");
        var persistedType = loaded.GetType("ScriptCore.PersistedClass");
        var reader = System.Runtime.Serialization.FormatterServices.GetUninitializedObject(readerType);
        var persistedClass = System.Runtime.Serialization.FormatterServices.GetUninitializedObject(persistedType);
        var read = persistedType.GetMethod("Read");
        var offset = fieldType.GetField("mRuntimeFieldHandleOrOffset");
        var fields = Array.CreateInstance(fieldType, 2);
        readerType.GetField("Fields").SetValue(reader, fields);
        read.Invoke(persistedClass, new[] { reader, (object)0 });
        Check(Equals(offset.GetValue(fields.GetValue(0)), new IntPtr(-1)), "first offset selects scalar read");
        Check(Equals(offset.GetValue(fields.GetValue(1)), IntPtr.Zero), "other field offsets are untouched");

        readerType.GetField("Fields").SetValue(reader, Array.CreateInstance(fieldType, 0));
        read.Invoke(persistedClass, new[] { reader, (object)0 });
    }

    private static byte[] CreateScalarFieldFixture()
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(2, 0, 0, 0)), "ScriptCore", ModuleKind.Dll))
        using (var stream = new MemoryStream())
        {
            var module = fixture.MainModule;
            var field = new TypeDefinition("ScriptCore", "PersistFastField",
                TypeAttributes.Public | TypeAttributes.SequentialLayout | TypeAttributes.Sealed,
                module.ImportReference(typeof(ValueType)));
            field.Fields.Add(new FieldDefinition("mRuntimeFieldHandleOrOffset", FieldAttributes.Public,
                module.TypeSystem.IntPtr));
            module.Types.Add(field);
            var array = new ArrayType(field);

            var reader = new TypeDefinition("Sims3.SimIFace", "FastStreamReader",
                TypeAttributes.Public, module.TypeSystem.Object);
            var readerFields = new FieldDefinition("Fields", FieldAttributes.Public, array);
            reader.Fields.Add(readerFields);
            module.Types.Add(reader);

            var imports = new TypeDefinition("ScriptCore", "PersistImports",
                TypeAttributes.Public, module.TypeSystem.Object);
            var lookup = new MethodDefinition("Serializer_LookupFieldOffsets",
                MethodAttributes.Public | MethodAttributes.Static, module.TypeSystem.UInt32);
            lookup.Parameters.Add(new ParameterDefinition(array));
            lookup.ImplAttributes = MethodImplAttributes.InternalCall;
            imports.Methods.Add(lookup);
            module.Types.Add(imports);

            var persisted = new TypeDefinition("ScriptCore", "PersistedClass",
                TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(persisted);
            foreach (string name in new[] { "Read", "Write" })
            {
                var method = new MethodDefinition(name, MethodAttributes.Public, module.TypeSystem.Void);
                method.Parameters.Add(new ParameterDefinition(reader));
                method.Parameters.Add(new ParameterDefinition(module.TypeSystem.Int32));
                persisted.Methods.Add(method);
                var il = method.Body.GetILProcessor();
                il.Emit(OpCodes.Ldarg_1);
                il.Emit(OpCodes.Ldfld, readerFields);
                il.Emit(OpCodes.Call, lookup);
                il.Emit(OpCodes.Pop);
                il.Emit(OpCodes.Ret);
            }
            var list = new MethodDefinition("InitFieldList", MethodAttributes.Public | MethodAttributes.Static,
                module.ImportReference(typeof(System.Reflection.FieldInfo[])));
            list.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(Type))));
            persisted.Methods.Add(list);
            var listIl = list.Body.GetILProcessor();
            listIl.Emit(OpCodes.Ldarg_0);
            listIl.Emit(OpCodes.Ldc_I4_S, (sbyte)52);
            listIl.Emit(OpCodes.Callvirt, module.ImportReference(typeof(Type).GetMethod("GetFields",
                new[] { typeof(System.Reflection.BindingFlags) })));
            listIl.Emit(OpCodes.Ret);
            fixture.Write(stream);
            return stream.ToArray();
        }
    }

#pragma warning disable 169, 414
    private class SavedRoot<T>
    {
        private T item;
        private int hidden = 1;
        public int covered = 8;
        protected int shared = 2;
    }

    private class SavedMiddle : SavedRoot<string>
    {
        private int hidden = 3;
        private new int covered = 7;
        public int open = 4;
        public static int common = 5;
    }

    private sealed class SavedLeaf : SavedMiddle
    {
        private int own = 6;
    }

#pragma warning restore 169, 414

    // The game's writer lists the fields of an object with one GetFields call. Its own
    // saves hold the fields of the class first, then those of every base, private ones
    // and hidden names included.
    private static void ListsSavedFieldsOfEveryBaseClass()
    {
        foreach (var site in new[]
        {
            new[] { "ScriptCore", "ScriptCore", "PersistedClass", "InitFieldList" },
            new[] { "SimIFace", "Sims3.SimIFace", "RenameAttribute", "FindFieldByOldName" }
        })
        {
            byte[] image = AssemblyRewriter.Rewrite(CreateFieldListFixture(site));
            Check(ReferenceEquals(AssemblyRewriter.Rewrite(image), image), "field list redirected only once");
            var type = System.Reflection.Assembly.Load(image).GetType(site[1] + "." + site[2]);
            Func<string, Type, string> list = (method, owner) => String.Join(" ", Array.ConvertAll(
                (System.Reflection.FieldInfo[])type.GetMethod(method).Invoke(null, new object[] { owner }),
                field => field.DeclaringType.Name + "." + field.Name));
            Check(list(site[3], typeof(SavedLeaf)) == "SavedLeaf.own SavedMiddle.hidden SavedMiddle.covered SavedMiddle.open "
                + "SavedRoot`1.item SavedRoot`1.hidden SavedRoot`1.covered SavedRoot`1.shared", "fields of every base in the saved order");
            var fields = (System.Reflection.FieldInfo[])type.GetMethod(site[3])
                .Invoke(null, new object[] { typeof(SavedLeaf) });
            var saved = new SavedLeaf();
            fields[4].SetValue(saved, "kept");
            for (int index = 0; index < fields.Length; ++index)
                if (index != 4)
                    fields[index].SetValue(saved, 10 + index);
            var loaded = new SavedLeaf();
            foreach (var field in fields)
            {
                // The reader knows the name alone and gives both values to the nearest field.
                if (field == fields[5] || field == fields[6])
                    continue;
                var found = AssemblyRewriter.CompleteInheritedSavedFieldLookup(typeof(SavedLeaf).GetField(field.Name,
                    System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.Public
                    | System.Reflection.BindingFlags.NonPublic), typeof(SavedLeaf), field.Name);
                found.SetValue(loaded, field.GetValue(saved));
                Check(Equals(field.GetValue(loaded), field.GetValue(saved)), "saved and loaded " + field.Name);
            }
            Check(Equals(fields[1].GetValue(saved), 11) && Equals(fields[5].GetValue(saved), 15),
                "both fields of a hidden name are written");
            Check(list(site[3], typeof(object)) == "", "a class without fields");
            Check(!list("Other", typeof(SavedLeaf)).Contains("SavedRoot`1.item"), "other callers keep GetFields");
        }
    }

    private static byte[] CreateFieldListFixture(string[] site)
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition(site[0], new Version(1, 0)), site[0], ModuleKind.Dll))
        using (var stream = new MemoryStream())
        {
            var module = fixture.MainModule;
            var type = new TypeDefinition(site[1], site[2], TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(type);
            foreach (string name in new[] { site[3], "Other" })
            {
                var method = new MethodDefinition(name, MethodAttributes.Public | MethodAttributes.Static,
                    module.ImportReference(typeof(System.Reflection.FieldInfo[])));
                method.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(Type))));
                type.Methods.Add(method);
                var il = method.Body.GetILProcessor();
                il.Emit(OpCodes.Ldarg_0);
                il.Emit(OpCodes.Ldc_I4_S, (sbyte)(System.Reflection.BindingFlags.Instance
                    | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic));
                il.Emit(OpCodes.Callvirt, module.ImportReference(typeof(Type).GetMethod("GetFields",
                    new[] { typeof(System.Reflection.BindingFlags) })));
                il.Emit(OpCodes.Ret);
            }
            fixture.Write(stream);
            return stream.ToArray();
        }
    }

    // A save written or read with half of the fields looks healthy, so an unknown build
    // has to stop at the start.
    private static void RefusesScriptCoreWithoutTheSavedFieldCalls()
    {
        foreach (var site in new[]
        {
            new[] { "ScriptCore", "ScriptCore", "PersistedClass", "Renamed" },
            new[] { "SimIFace", "Sims3.SimIFace", "RenameAttribute", "Renamed" },
            new[] { "ScriptCore", "ScriptCore", "Persist", "Renamed" }
        })
        {
            string reason = null;
            try
            {
                AssemblyRewriter.Rewrite(CreateFieldListFixture(site));
            }
            catch (InvalidOperationException error)
            {
                reason = error.Message;
            }
            Check(reason != null && reason.Contains(site[2]), "named refusal of an unknown " + site[2]);
        }
    }

    private static void RestoresInheritedSavedFields()
    {
        using (var gameplay = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("Sims3GameplaySystems", new Version(1, 0)),
            "Sims3GameplaySystems", ModuleKind.Dll))
        using (var gameplayImage = new MemoryStream())
        using (var scriptCore = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore", ModuleKind.Dll))
        using (var scriptImage = new MemoryStream())
        {
            var systems = gameplay.MainModule;
            var gameObject = new TypeDefinition("Sims3.Gameplay.Abstracts", "GameObject",
                TypeAttributes.Public, systems.TypeSystem.Object);
            gameObject.Fields.Add(new FieldDefinition("mObjComponents", FieldAttributes.Private, systems.TypeSystem.Object));
            systems.Types.Add(gameObject);
            systems.Types.Add(new TypeDefinition("Fixture", "Actor", TypeAttributes.Public, gameObject));
            var picnicTable = new TypeDefinition("Fixture", "PicnicTable", TypeAttributes.Public, gameObject);
            picnicTable.Fields.Add(new FieldDefinition("mSeatingGroup", FieldAttributes.Private, systems.TypeSystem.Object));
            picnicTable.Fields.Add(new FieldDefinition("mInsideSeats", FieldAttributes.Private, systems.TypeSystem.Object));
            picnicTable.Fields.Add(new FieldDefinition("hidden", FieldAttributes.Private, systems.TypeSystem.Object));
            systems.Types.Add(picnicTable);
            var tableBase = new TypeDefinition("Fixture", "PicnicTableBase", TypeAttributes.Public, picnicTable);
            tableBase.Fields.Add(new FieldDefinition("hidden", FieldAttributes.Private, systems.TypeSystem.Object));
            systems.Types.Add(tableBase);
            var table = new TypeDefinition("Fixture", "PicnicTableBasic", TypeAttributes.Public, tableBase);
            table.Fields.Add(new FieldDefinition("own", FieldAttributes.Public, systems.TypeSystem.Object));
            systems.Types.Add(table);
            var seat = new TypeDefinition("Fixture", "Seat", TypeAttributes.Public, systems.TypeSystem.Object);
            seat.Fields.Add(new FieldDefinition("Container", FieldAttributes.Public, systems.TypeSystem.Object));
            systems.Types.Add(seat);
            gameplay.Write(gameplayImage);
            var fixtures = System.Reflection.Assembly.Load(gameplayImage.ToArray());
            var actor = fixtures.GetType("Fixture.Actor");

            var module = scriptCore.MainModule;
            var persist = new TypeDefinition("ScriptCore", "Persist", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(persist);
            var method = new MethodDefinition("LookupField", MethodAttributes.Public | MethodAttributes.Static,
                module.ImportReference(typeof(System.Reflection.FieldInfo)));
            method.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(Type))));
            method.Parameters.Add(new ParameterDefinition(module.TypeSystem.String));
            persist.Methods.Add(method);
            var il = method.Body.GetILProcessor();
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Ldarg_1);
            il.Emit(OpCodes.Ldc_I4, (int)(System.Reflection.BindingFlags.Instance
                | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic));
            il.Emit(OpCodes.Callvirt, module.ImportReference(
                typeof(Type).GetMethod("GetField", new[] { typeof(string), typeof(System.Reflection.BindingFlags) })));
            var ret = il.Create(OpCodes.Ret);
            il.Emit(OpCodes.Br_S, ret);
            il.Append(ret);
            scriptCore.Write(scriptImage);

            var image = AssemblyRewriter.Rewrite(scriptImage.ToArray());
            Check(ReferenceEquals(AssemblyRewriter.Rewrite(image), image), "inherited field lookup redirected only once");
            var lookup = System.Reflection.Assembly.Load(image).GetType("ScriptCore.Persist").GetMethod("LookupField");
            var field = (System.Reflection.FieldInfo)lookup.Invoke(null, new object[] { actor, "mObjComponents" });
            Check(field != null && field.IsPrivate && field.DeclaringType == actor.BaseType, "inherited game object components");
            Check(lookup.Invoke(null, new object[] { actor, "otherField" }) == null, "other fields use original lookup");
            Check(lookup.Invoke(null, new object[] { typeof(string), "mObjComponents" }) == null, "unrelated hierarchy unchanged");
            Check(AssemblyRewriter.CompleteInheritedSavedFieldLookup(field, actor, "mObjComponents") == field,
                "original field takes precedence");

            var tableType = fixtures.GetType("Fixture.PicnicTableBasic");
            var seatType = fixtures.GetType("Fixture.Seat");
            var loadedTable = System.Runtime.Serialization.FormatterServices.GetUninitializedObject(tableType);
            var outside = System.Runtime.Serialization.FormatterServices.GetUninitializedObject(seatType);
            var inside = System.Runtime.Serialization.FormatterServices.GetUninitializedObject(seatType);
            var seatingGroup = new List<object> { outside };
            var insideSeats = new[] { inside };
            var groupField = (System.Reflection.FieldInfo)lookup.Invoke(null, new object[] { tableType, "mSeatingGroup" });
            var insideField = (System.Reflection.FieldInfo)lookup.Invoke(null, new object[] { tableType, "mInsideSeats" });
            var containerField = (System.Reflection.FieldInfo)lookup.Invoke(null, new object[] { seatType, "Container" });
            Check(groupField != null && groupField.DeclaringType == tableType.BaseType.BaseType,
                "inherited PicnicTable seating group");
            Check(insideField != null && insideField.DeclaringType == groupField.DeclaringType,
                "inherited PicnicTable inside seats");
            groupField.SetValue(loadedTable, seatingGroup);
            insideField.SetValue(loadedTable, insideSeats);
            containerField.SetValue(outside, loadedTable);
            containerField.SetValue(inside, loadedTable);
            Check(ReferenceEquals(((List<object>)groupField.GetValue(loadedTable))[0], outside)
                && ReferenceEquals(containerField.GetValue(outside), loadedTable), "outside seat graph");
            Check(ReferenceEquals(((object[])insideField.GetValue(loadedTable))[0], inside)
                && ReferenceEquals(containerField.GetValue(inside), loadedTable), "inside seat graph");
            var hiddenField = (System.Reflection.FieldInfo)lookup.Invoke(null, new object[] { tableType, "hidden" });
            Check(hiddenField != null && hiddenField.DeclaringType == tableType.BaseType, "nearest field of a hidden name");
            Check(ReferenceEquals(lookup.Invoke(null, new object[] { tableType, "own" }), tableType.GetField("own")),
                "declared field remains available");
        }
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
