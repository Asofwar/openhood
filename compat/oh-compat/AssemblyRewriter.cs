using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using Mono.Cecil;
using Mono.Cecil.Cil;
using Sims3.Collections;
using RuntimeOpCode = System.Reflection.Emit.OpCode;
using RuntimeOpCodes = System.Reflection.Emit.OpCodes;
using RuntimeOpCodeType = System.Reflection.Emit.OpCodeType;
using RuntimeOperandType = System.Reflection.Emit.OperandType;

namespace OpenHood.Compat
{
    /// <summary>Applies the supported legacy redirects in memory.</summary>
    public static class AssemblyRewriter
    {
        private static readonly object sync = new object();
        private static readonly MemoryAssemblyResolver dependencies = new MemoryAssemblyResolver();
        private static readonly Dictionary<ushort, RuntimeOpCode> cil = GetCilOpcodes();

        internal static T WithDependencies<T>(Func<MemoryAssemblyResolver, T> action)
        {
            lock (sync)
                return action(dependencies);
        }

        /// <summary>Registers metadata for an in-memory dependency until cleared.</summary>
        public static bool RegisterDependency(byte[] image)
        {
            lock (sync)
            {
                if (!dependencies.Register(image))
                    return false;
                SavedTaskRewrite.TrackOriginal(image, dependencies.Reader());
                return true;
            }
        }

        /// <summary>Enables checked continuation rewrites for this managed boot.</summary>
        public static bool EnableSavedTaskContinuations()
        {
            lock (sync)
                return SavedTaskRewrite.Enable();
        }

        /// <summary>
        /// Keeps a legacy framework image that is not loaded, so that saved task words can be
        /// located against the framework bodies the original translator saw.
        /// </summary>
        public static bool RegisterLayoutImage(byte[] image)
        {
            lock (sync)
            {
                if (!SavedTaskRewrite.IsEnabled)
                    return false;
                SavedTaskLayout.Register(image);
                return true;
            }
        }

        /// <summary>Releases the metadata retained for rewriting images.</summary>
        public static bool ClearDependencies()
        {
            lock (sync)
            {
                dependencies.Dispose();
                SavedTaskRewrite.ClearOriginalImages();
                TaskFrameCapture.ClearCalls();
            }
            return true;
        }

        /// <summary>
        /// Redirects legacy type references and selected compatibility entry points.
        /// Returns the input bytes unchanged when no redirect applies.
        /// </summary>
        public static byte[] Rewrite(byte[] image)
        {
            lock (sync)
                return RewriteLocked(image);
        }

        private static readonly HashSet<string> gameAssemblies = new HashSet<string>(StringComparer.Ordinal)
        {
            "ScriptCore", "SimIFace", "Sims3Metadata", "UI", "Sims3GameplaySystems", "Sims3GameplayObjects",
            "Sims3StoreObjects"
        };
        private static readonly HashSet<Guid> unread = new HashSet<Guid>();

        /// <summary>
        /// Mono reads a method body at its first call, so a mod with a damaged body can still run. Such a mod
        /// keeps its own image, and the log names it once. An error in an assembly of the game stops the start.
        /// </summary>
        internal static void KeepUnread(ModuleDefinition module, Exception error)
        {
            string name = module.Assembly.Name.Name;
            if (gameAssemblies.Contains(name))
                throw new InvalidOperationException("Cannot rewrite " + name + ": " + error.Message, error);
            TaskFrameCapture.Forget(module.Mvid);
            if (unread.Add(module.Mvid))
                Console.Error.WriteLine("SCRIPT_ASSEMBLY_NOT_REWRITTEN " + name + ", saves do not keep tasks that wait in it: "
                    + error.GetType().Name + ": " + error.Message.Replace("\r", "").Replace("\n", " "));
        }

        internal static bool HasUnread
        {
            get { return unread.Count != 0; }
        }

        internal static bool IsUnread(ModuleDefinition module)
        {
            return unread.Contains(module.Mvid);
        }

        private static byte[] RewriteLocked(byte[] image)
        {
            using (var input = new MemoryStream(image, false))
            using (var assembly = AssemblyDefinition.ReadAssembly(input, dependencies.Reader()))
            {
                try
                {
                    return Rewrite(assembly, image);
                }
                catch (Exception error)
                {
                    KeepUnread(assembly.MainModule, error);
                    return image;
                }
            }
        }

        private static byte[] Rewrite(AssemblyDefinition assembly, byte[] image)
        {
            var module = assembly.MainModule;
            AssemblyNameReference redirect = null;
            foreach (var type in module.GetTypeReferences())
            {
                if (!IsQueueTypeFrom(type, "System"))
                    continue;

                if (redirect == null)
                    redirect = FindOrAddRedirect(module);
                type.Scope = redirect;
            }

            bool selfReferenceBound = BindUnsignedSelfReference(module);
            bool reflectionRedirected = RedirectReflection(module);
            bool fieldLookupRedirected = RedirectPersistedFieldLookup(module);
            bool inheritedLookupRedirected = RedirectInheritedSavedFieldLookup(module);
            bool fieldListRedirected = RedirectSavedFieldList(module);
            bool checksumRedirected = RedirectSavedMethodChecksum(module);
            bool methodHandlesRedirected = RedirectMethodHandles(module);
            bool objectCreationRepaired = RepairObjectCreation(module);
            bool objectCreationRedirected = RedirectObjectCreation(module);
            bool lockKeysRedirected = RouteLockBridge.Redirect(module);
            bool footprintRedirected = FootprintBridge.Redirect(module);
            bool puddlesRedirected = PuddleBridge.Redirect(module);
            bool pondsRedirected = PondBridge.Redirect(module);
            bool roadPlacesRedirected = RoadPlacesBridge.Redirect(module);
            bool soundCallbacksRedirected = AudioCallbackBridge.Redirect(module);
            bool soundModifiersRedirected = AudioModifierBridge.Redirect(module);
            bool soundArraysRedirected = SoundArrayBridge.Redirect(module);
            bool frameWaitAdapted = RedirectSceneWait(module, "GameUtils", "GameUtils_WaitForFrameEvaluation",
                "WaitForFrameEvaluation");
            bool detailWaitAdapted = RedirectSceneWait(module, "World", "World_WaitForDetailedLots",
                "WaitForDetailedLots");
            bool sceneWaitAdapted = RedirectSceneWait(module, "GameUtils", "GameUtils_WaitForSceneReadiness",
                "WaitForSceneReadiness");
            bool yieldCheckRedirected = RedirectYieldCheck(module);
            bool finalizerQueueGuarded = GuardFinalizerQueue(module);
            bool finalizersDeferred = DeferFinalizers(module);
            bool enumHashRedirected = EnumSimpleHash.Redirect(module);
            bool continuationRedirected = SavedTaskRewrite.Rewrite(module, dependencies.Reader());
            bool captureRedirected = TaskFrameCapture.Rewrite(module, image, dependencies.Modules);
            if (redirect == null && !selfReferenceBound && !reflectionRedirected
                && !fieldLookupRedirected && !inheritedLookupRedirected && !fieldListRedirected
                && !checksumRedirected && !methodHandlesRedirected && !objectCreationRepaired
                && !objectCreationRedirected && !lockKeysRedirected && !footprintRedirected && !puddlesRedirected && !pondsRedirected && !roadPlacesRedirected && !soundCallbacksRedirected && !soundModifiersRedirected && !soundArraysRedirected
                && !frameWaitAdapted && !detailWaitAdapted && !sceneWaitAdapted && !yieldCheckRedirected && !finalizerQueueGuarded && !finalizersDeferred && !enumHashRedirected && !continuationRedirected
                && !captureRedirected)
                return image;

            using (var output = new MemoryStream())
            {
                assembly.Write(output);
                if (continuationRedirected)
                    SavedTaskRewrite.NoteRewritten(module);
                return output.ToArray();
            }
        }

        // The original answers this method itself. It refuses a wait while an object
        // of a world is initialized, unless the switch of the game forbids waits anyway.
        private static bool RedirectYieldCheck(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "SimIFace")
                return false;
            var type = module.GetType("Sims3.SimIFace.Simulator");
            if (type == null)
                return false;
            Func<string, int, MethodDefinition> find = (name, count) => type.Methods.SingleOrDefault(method =>
                method.Name == name && method.IsStatic && method.HasBody && method.Parameters.Count == count
                && method.ReturnType.FullName == "System.Boolean");
            var disabled = find("get_YieldingDisabled", 0);
            var check = find("CheckYieldingContext", 1);
            if (disabled == null || check == null || check.Parameters[0].ParameterType.FullName != "System.Boolean")
                return false;
            var original = check.Body.Instructions[0];
            var il = check.Body.GetILProcessor();
            foreach (var instruction in new[]
            {
                il.Create(OpCodes.Call, disabled),
                il.Create(OpCodes.Brtrue, original),
                il.Create(OpCodes.Ldarg_0),
                il.Create(OpCodes.Call, module.ImportReference(typeof(ManagedTaskBridge).GetMethod("RefusesWait"))),
                il.Create(OpCodes.Brfalse, original),
                il.Create(OpCodes.Ldc_I4_0),
                il.Create(OpCodes.Ret)
            })
                il.InsertBefore(original, instruction);
            return true;
        }

        // Every finalizer of the game starts with "if (FinalizerGate.Defer(this finalizer)) return;". The
        // delegate holds exactly this method, so a class of a mod below it is not finalized twice. The
        // check stands before the try of the compiler, otherwise the base would be finalized too early.
        private static bool DeferFinalizers(ModuleDefinition module)
        {
            if (!gameAssemblies.Contains(module.Assembly.Name.Name))
                return false;
            var finalizers = module.GetTypes().SelectMany(type => type.Methods).Where(method => method.Name == "Finalize" && method.IsVirtual
                    && method.HasBody && !method.HasParameters
                    && !method.Body.Instructions.Any(CallsFinalizerGate)).ToArray();
            if (finalizers.Length == 0)
                return false;
            var create = module.ImportReference(typeof(FinalizerGate.Finalizer).GetConstructors()[0]);
            var defer = module.ImportReference(typeof(FinalizerGate).GetMethod("Defer"));
            foreach (var finalizer in finalizers)
            {
                var original = finalizer.Body.Instructions[0];
                var il = finalizer.Body.GetILProcessor();
                foreach (var instruction in new[]
                {
                    il.Create(OpCodes.Ldarg_0),
                    il.Create(OpCodes.Ldftn, InOwnClass(finalizer)),
                    il.Create(OpCodes.Newobj, create),
                    il.Create(OpCodes.Call, defer),
                    il.Create(OpCodes.Brfalse, original),
                    il.Create(OpCodes.Ret)
                })
                    il.InsertBefore(original, instruction);
                finalizer.Body.MaxStackSize = Math.Max(finalizer.Body.MaxStackSize, 2);
            }
            return true;
        }

        // Code inside a generic class names its own methods through Class<T>.
        private static MethodReference InOwnClass(MethodDefinition method)
        {
            if (!method.DeclaringType.HasGenericParameters)
                return method;
            var type = new GenericInstanceType(method.DeclaringType);
            foreach (var parameter in method.DeclaringType.GenericParameters)
                type.GenericArguments.Add(parameter);
            return new MethodReference(method.Name, method.ReturnType, type) { HasThis = true };
        }

        private static bool CallsFinalizerGate(Instruction instruction)
        {
            var target = instruction.Operand as MethodReference;
            return target != null && target.Name == "Defer"
                && target.DeclaringType.FullName == typeof(FinalizerGate).FullName;
        }

        // The original runs finalizers on the thread of the tasks, between two passes. Mono has for them
        // a thread of their own, so an item could still be added to the list that DisposeAll walks.
        // DisposeAll takes the list away first and then passes the lock once: an Enqueue that saw
        // the old list has ended by then, and a later one sees the new list. The lock is not held
        // while the items are disposed.
        private static bool GuardFinalizerQueue(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "SimIFace")
                return false;
            var type = module.GetType("Sims3.SimIFace.FinalizerQueue");
            if (type == null)
                return false;
            Func<string, int, MethodDefinition> find = (name, count) => type.Methods.SingleOrDefault(method =>
                method.Name == name && !method.IsStatic && method.HasBody && method.Parameters.Count == count);
            var enqueue = find("Enqueue", 1);
            var dispose = find("DisposeAll", 0);
            if (enqueue == null || dispose == null || enqueue.IsSynchronized)
                return false;
            var walk = dispose.Body.Instructions.SingleOrDefault(op => op.OpCode == OpCodes.Callvirt
                && ((MethodReference)op.Operand).Name == "GetEnumerator");
            // The list is loaded from a local variable right before the call.
            var list = walk == null ? null : walk.Previous;
            if (list == null || list.OpCode != OpCodes.Ldloc_0)
                return false;
            enqueue.IsSynchronized = true;
            var monitorType = new TypeReference("System.Threading", "Monitor", module, module.TypeSystem.CoreLibrary);
            Func<string, MethodReference> monitor = name =>
            {
                var method = new MethodReference(name, module.TypeSystem.Void, monitorType);
                method.Parameters.Add(new ParameterDefinition(module.TypeSystem.Object));
                return method;
            };
            var il = dispose.Body.GetILProcessor();
            var first = il.Create(OpCodes.Ldarg_0);
            foreach (var instruction in new[]
            {
                first,
                il.Create(OpCodes.Call, monitor("Enter")),
                il.Create(OpCodes.Ldarg_0),
                il.Create(OpCodes.Call, monitor("Exit"))
            })
                il.InsertBefore(list, instruction);
            foreach (var instruction in dispose.Body.Instructions)
                if (instruction.Operand == list)
                    instruction.Operand = first;
            return true;
        }

        private static bool RedirectSceneWait(ModuleDefinition module, string typeName, string entry, string bridgeName)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var type = module.GetType("ScriptCore." + typeName);
            if (type == null)
                return false;
            var bridge = typeof(ManagedTaskBridge).GetMethod(bridgeName);
            var signature = bridge.GetParameters().Select(parameter => parameter.ParameterType.FullName);
            var import = type.Methods.SingleOrDefault(method => method.Name == entry
                && method.IsStatic && method.IsPInvokeImpl && method.ReturnType.FullName == "System.Void"
                && method.PInvokeInfo.EntryPoint == entry
                && method.Parameters.Select(parameter => parameter.ParameterType.FullName).SequenceEqual(signature));
            if (import == null)
                return false;
            var calls = type.Methods.Where(method => method.HasBody).SelectMany(method => method.Body.Instructions)
                .Where(instruction => instruction.OpCode == OpCodes.Call && ReferenceEquals(instruction.Operand, import))
                .ToArray();
            foreach (var call in calls)
                call.Operand = module.ImportReference(bridge);
            return calls.Length != 0;
        }

        private static bool RedirectObjectCreation(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            bool overlay = module.Mvid == new Guid("68bdb599-81c9-42aa-a5f2-20f2cf7ae4d2");
            if (!overlay && module.Mvid != new Guid("3af857ee-565f-4f38-9ede-12b34a086c39"))
                return false;

            var simulator = module.GetType("ScriptCore.Simulator");
            if (simulator == null)
                return false;
            var import = simulator.Methods.SingleOrDefault(method =>
                method.Name == "Simulator_CreateObjectImpl" && method.IsStatic && method.IsPInvokeImpl
                && method.ReturnType.FullName == "System.UInt64"
                && method.Parameters.Select(parameter => parameter.ParameterType.FullName).SequenceEqual(
                    new[] { "System.UInt64", "System.UInt32", "System.UInt32", "System.Byte[]" }));
            var create = simulator.Methods.SingleOrDefault(method =>
                method.Name == "CreateObject" && !method.IsStatic && method.HasBody
                && method.ReturnType.FullName == "Sims3.SimIFace.ObjectGuid"
                && method.Parameters.Select(parameter => parameter.ParameterType.FullName).SequenceEqual(
                    new[] { "Sims3.SimIFace.ResourceKey", "System.Collections.Hashtable" }));
            if (import == null || create == null || !(import.Parameters[3].MarshalInfo is SafeArrayMarshalInfo)
                || create.Body.CodeSize != (overlay ? 0x304 : 0x2fa))
                return false;

            var calls = create.Body.Instructions.Where(instruction => instruction.OpCode == OpCodes.Call
                && ReferenceEquals(instruction.Operand, import)).ToArray();
            if (!calls.Select(instruction => instruction.Offset)
                .SequenceEqual(new[] { 0x2ca, overlay ? 0x2f3 : 0x2ee }))
                return false;

            // Keep the original wrapper, including its serialization, fallback, and ErrorTrap hooks.
            var bridge = module.ImportReference(typeof(BootTrace).GetMethod("CreateNativeObject"));
            foreach (var call in calls)
                call.Operand = bridge;
            return true;
        }

        private static bool RepairObjectCreation(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore"
                || module.Mvid != new Guid("68bdb599-81c9-42aa-a5f2-20f2cf7ae4d2"))
                return false;

            var simulator = module.GetType("ScriptCore.Simulator");
            var create = simulator == null ? null : simulator.Methods.SingleOrDefault(method =>
                method.Name == "CreateObject" && !method.IsStatic && method.HasBody
                && method.ReturnType.FullName == "Sims3.SimIFace.ObjectGuid"
                && method.Parameters.Count == 2
                && method.Parameters[0].ParameterType.FullName == "Sims3.SimIFace.ResourceKey"
                && method.Parameters[1].ParameterType.FullName == "System.Collections.Hashtable");
            if (create == null || create.Body.CodeSize != 0x304 || create.Body.Variables.Count != 26
                || create.Body.ExceptionHandlers.Count != 4)
                return false;

            var instructions = create.Body.Instructions;
            return RepairObjectCreationReturns(create,
                instructions.SingleOrDefault(instruction => instruction.Offset == 0x2ac),
                instructions.SingleOrDefault(instruction => instruction.Offset == 0x2da),
                instructions.SingleOrDefault(instruction => instruction.Offset == 0x2db),
                instructions.SingleOrDefault(instruction => instruction.Offset == 0x303));
        }

        private static bool RepairObjectCreationReturns(MethodDefinition method, Instruction firstAddress,
            Instruction firstReturn, Instruction secondAddress, Instruction secondReturn)
        {
            if (firstAddress == null || firstAddress.OpCode != OpCodes.Ldloca_S
                || secondAddress == null || secondAddress.OpCode != OpCodes.Ldloca_S
                || firstReturn == null || firstReturn.OpCode != OpCodes.Ret
                || secondReturn == null || secondReturn.OpCode != OpCodes.Ret
                || firstReturn.Next != secondAddress
                || method.Body.Variables.Count == 0)
                return false;

            var local = method.Body.Variables[0];
            if (!ReferenceEquals(firstAddress.Operand, local) || !ReferenceEquals(secondAddress.Operand, local)
                || local.VariableType.FullName != method.ReturnType.FullName
                || !HasObjectCreationHook(firstReturn, method.ReturnType.FullName)
                || !HasObjectCreationHook(secondReturn, method.ReturnType.FullName))
                return false;

            // The overlay constructs both values on the stack, leaving the original local addresses unused.
            firstAddress.OpCode = OpCodes.Nop;
            firstAddress.Operand = null;
            secondAddress.OpCode = OpCodes.Nop;
            secondAddress.Operand = null;
            return true;
        }

        private static bool HasObjectCreationHook(Instruction ret, string guid)
        {
            var hookCall = ret.Previous;
            var boolean = hookCall == null ? null : hookCall.Previous;
            var construction = boolean == null ? null : boolean.Previous;
            return construction != null && construction.OpCode == OpCodes.Newobj
                && construction.Operand is MethodReference
                && ((MethodReference)construction.Operand).FullName == "System.Void " + guid + "::.ctor(System.UInt64)"
                && boolean.OpCode == OpCodes.Ldc_I4_1
                && hookCall.OpCode == OpCodes.Call && hookCall.Operand is MethodReference
                && ((MethodReference)hookCall.Operand).FullName ==
                    guid + " ScriptCore.ExceptionTrap::ProcessObjectGuid(" + guid + ",System.Boolean)";
        }

        private static bool BindUnsignedSelfReference(ModuleDefinition module)
        {
            var identity = module.Assembly.Name;
            if (identity.HasPublicKey)
                return false;

            bool changed = false;
            foreach (var reference in module.AssemblyReferences)
            {
                if (reference.Name == identity.Name && reference.Culture == identity.Culture
                    && reference.PublicKeyToken.Length == 0 && reference.Version == new Version(0, 0, 0, 0)
                    && reference.Version != identity.Version)
                {
                    reference.Version = identity.Version;
                    changed = true;
                }
            }
            return changed;
        }

        private static bool RedirectReflection(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;

            var reflection = module.GetType("ScriptCore.Reflection");
            if (reflection == null)
                return false;

            var methods = reflection.Methods.Where(method => method.IsInternalCall
                && (method.Name == "Reflection_GetTypeClassification"
                    || method.Name == "Reflection_IsTypeAssignableFrom")).ToArray();
            if (methods.Length == 0)
                return false;

            var simInterface = module.AssemblyReferences.Single(reference => reference.Name == "SimIFace");
            var shared = dependencies.Resolve(simInterface).MainModule.GetType("Sims3.SimIFace.ReflectionShared");
            if (shared == null)
                throw new TypeLoadException("SimIFace does not expose ReflectionShared.");

            foreach (var method in methods)
            {
                bool classification = method.Name == "Reflection_GetTypeClassification";
                var result = classification ? MetadataType.UInt32 : MetadataType.Boolean;
                int inputs = classification ? 1 : 2;
                if (!IsReflectionSignature(method, result, inputs))
                    throw new InvalidOperationException("Unsupported internal reflection signature: " + method.FullName);

                var target = shared.Methods.Single(candidate => candidate.Name == method.Name
                    && candidate.IsPublic && candidate.HasBody
                    && IsReflectionSignature(candidate, result, inputs));
                method.ImplAttributes &= ~(MethodImplAttributes.InternalCall
                    | MethodImplAttributes.CodeTypeMask | MethodImplAttributes.ManagedMask);
                method.Body = new MethodBody(method);
                var il = method.Body.GetILProcessor();
                foreach (var parameter in method.Parameters)
                    il.Emit(OpCodes.Ldarg, parameter);
                il.Emit(OpCodes.Call, module.ImportReference(target));
                il.Emit(OpCodes.Ret);
            }
            return true;
        }

        private static bool IsReflectionSignature(MethodDefinition method, MetadataType result, int inputs)
        {
            return method.IsStatic && !method.HasGenericParameters
                && method.ReturnType.MetadataType == result && method.Parameters.Count == inputs
                && method.Parameters.All(parameter => parameter.ParameterType.FullName == "System.Type");
        }

        private static bool RedirectPersistedFieldLookup(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var persistedClass = module.GetType("ScriptCore.PersistedClass");
            var imports = module.GetType("ScriptCore.PersistImports");
            if (persistedClass == null || imports == null)
                return false;

            var lookup = imports.Methods.SingleOrDefault(method => method.Name == "Serializer_LookupFieldOffsets"
                && method.IsStatic && method.IsPInvokeImpl && method.Parameters.Count == 1
                && method.Parameters[0].ParameterType.FullName == "ScriptCore.PersistFastField[]"
                && method.Parameters[0].MarshalInfo is CustomMarshalInfo);
            if (lookup != null)
            {
                var capture = module.ImportReference(typeof(SerializerBridge).GetMethod("Capture"));
                bool captured = false;
                foreach (var method in persistedClass.Methods.Where(m => m.HasBody
                    && (m.Name == "Read" || m.Name == "InitFieldList")))
                    foreach (var instruction in method.Body.Instructions)
                    {
                        var getter = instruction.Operand as MethodReference;
                        if ((instruction.OpCode != OpCodes.Callvirt && instruction.OpCode != OpCodes.Call)
                            || getter == null || getter.DeclaringType.FullName != "System.Reflection.FieldInfo"
                            || getter.Name != "get_FieldHandle" || !getter.HasThis || getter.Parameters.Count != 0
                            || getter.ReturnType.FullName != "System.RuntimeFieldHandle")
                            continue;
                        instruction.OpCode = OpCodes.Call;
                        instruction.Operand = capture;
                        captured = true;
                    }
                return captured;
            }

            var read = persistedClass.Methods.SingleOrDefault(method => method.Name == "Read"
                && method.HasBody && !method.IsStatic && method.ReturnType.MetadataType == MetadataType.Void
                && method.Parameters.Count == 2
                && method.Parameters[0].ParameterType.FullName == "Sims3.SimIFace.FastStreamReader"
                && method.Parameters[1].ParameterType.MetadataType == MetadataType.Int32);
            if (read == null)
                return false;

            bool changed = false;
            foreach (var instruction in read.Body.Instructions)
            {
                var target = instruction.Operand as MethodDefinition;
                if (instruction.OpCode != OpCodes.Call || target == null || target.DeclaringType != imports
                    || target.Name != "Serializer_LookupFieldOffsets" || !target.IsStatic
                    || target.ReturnType.MetadataType != MetadataType.UInt32 || target.Parameters.Count != 1
                    || target.Parameters[0].ParameterType.FullName != "ScriptCore.PersistFastField[]")
                    continue;

                var fallback = typeof(AssemblyRewriter).GetMethod("UseScalarFieldRead");
                instruction.Operand = module.ImportReference(fallback);
                changed = true;
            }
            return changed;
        }

        // The game's writer and its search for renamed fields expect GetFields to
        // return the private fields of the base classes too.
        private static bool RedirectSavedFieldList(ModuleDefinition module)
        {
            bool writer = module.Assembly.Name.Name == "ScriptCore";
            if (!writer && module.Assembly.Name.Name != "SimIFace")
                return false;
            var type = module.GetType(writer ? "ScriptCore.PersistedClass" : "Sims3.SimIFace.RenameAttribute");
            if (type == null)
                return false;
            bool changed = false, present = false;
            foreach (var method in type.Methods.Where(m => m.HasBody
                && m.Name == (writer ? "InitFieldList" : "FindFieldByOldName")))
                foreach (var instruction in method.Body.Instructions)
                {
                    var target = instruction.Operand as MethodReference;
                    present |= target != null && target.Name == "ListSavedFields";
                    if (instruction.OpCode != OpCodes.Callvirt || target == null || target.Name != "GetFields"
                        || target.DeclaringType.FullName != "System.Type" || target.Parameters.Count != 1)
                        continue;
                    instruction.OpCode = OpCodes.Call;
                    instruction.Operand = module.ImportReference(typeof(AssemblyRewriter).GetMethod("ListSavedFields"));
                    changed = true;
                }
            if (!changed && !present)
                throw new InvalidOperationException("Saves would lose fields: " + type.FullName
                    + " of this " + module.Assembly.Name.Name + " has no known GetFields call.");
            return changed;
        }

        /// <summary>
        /// Lists the fields of a type and then those of each base type, private ones
        /// included. Saves of the original game hold their fields in this order.
        /// </summary>
        public static System.Reflection.FieldInfo[] ListSavedFields(Type type, System.Reflection.BindingFlags flags)
        {
            var fields = new List<System.Reflection.FieldInfo>();
            for (; type != null; type = type.BaseType)
                fields.AddRange(type.GetFields(flags | System.Reflection.BindingFlags.DeclaredOnly));
            return fields.ToArray();
        }

        private static bool RedirectInheritedSavedFieldLookup(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var persist = module.GetType("ScriptCore.Persist");
            if (persist == null)
                return false;
            var lookup = persist.Methods.SingleOrDefault(method => method.Name == "LookupField"
                && method.IsStatic && method.HasBody && !method.Body.HasExceptionHandlers
                && method.ReturnType.FullName == "System.Reflection.FieldInfo" && method.Parameters.Count == 2
                && method.Parameters[0].ParameterType.FullName == "System.Type"
                && method.Parameters[1].ParameterType.MetadataType == MetadataType.String);
            if (lookup == null)
                throw new InvalidOperationException("Saved fields would not be read: ScriptCore.Persist"
                    + " of this ScriptCore has no known LookupField.");

            var returns = lookup.Body.Instructions.Where(instruction => instruction.OpCode == OpCodes.Ret).ToArray();
            var fallback = module.ImportReference(typeof(AssemblyRewriter).GetMethod("CompleteInheritedSavedFieldLookup"));
            if (lookup.Body.Instructions.Any(instruction => instruction.Operand is MethodReference
                && ((MethodReference)instruction.Operand).FullName == fallback.FullName))
                return false;

            var il = lookup.Body.GetILProcessor();
            foreach (var ret in returns)
            {
                // Keep branch targets valid by retaining each original return instruction.
                ret.OpCode = OpCodes.Ldarg_0;
                var name = il.Create(OpCodes.Ldarg_1);
                var call = il.Create(OpCodes.Call, fallback);
                il.InsertAfter(ret, name);
                il.InsertAfter(name, call);
                il.InsertAfter(call, il.Create(OpCodes.Ret));
            }
            return returns.Length != 0;
        }

        /// <summary>
        /// Finds the saved field nearest to the type, private base fields included, as the
        /// original GetField does. Keeps the result of the game's own search otherwise.
        /// </summary>
        public static System.Reflection.FieldInfo CompleteInheritedSavedFieldLookup(
            System.Reflection.FieldInfo field, Type owner, string name)
        {
            if (String.IsNullOrEmpty(name))
                return field;
            for (var type = owner; type != null; type = type.BaseType)
            {
                var matches = type.GetMember(name, System.Reflection.MemberTypes.Field,
                    System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.Public
                    | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.DeclaredOnly);
                if (matches.Length != 0)
                    return (System.Reflection.FieldInfo)matches[0];
            }
            return field;
        }

        /// <summary>Selects the installed reader's per-field path for a persisted field table.</summary>
        public static uint UseScalarFieldRead(Array fields)
        {
            if (fields == null)
                throw new ArgumentNullException("fields");
            var element = fields.GetType().GetElementType();
            if (fields.Rank != 1 || fields.GetLowerBound(0) != 0 || element == null || !element.IsValueType
                || element.FullName != "ScriptCore.PersistFastField" || element.Assembly.GetName().Name != "ScriptCore")
                throw new ArgumentException("Unsupported persisted field array.", "fields");

            var offset = element.GetField("mRuntimeFieldHandleOrOffset", System.Reflection.BindingFlags.Instance
                | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic
                | System.Reflection.BindingFlags.DeclaredOnly);
            if (offset == null || offset.FieldType != typeof(IntPtr))
                throw new MissingFieldException(element.FullName, "mRuntimeFieldHandleOrOffset");

            if (fields.Length != 0)
            {
                // A negative first offset selects scalar field reads for the entire record.
                object first = fields.GetValue(0);
                offset.SetValue(first, new IntPtr(-1));
                fields.SetValue(first, 0);
            }
            return 0;
        }

        private static bool RedirectSavedMethodChecksum(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var tasks = module.GetType("ScriptCore.TaskStateCollection");
            var control = module.GetType("ScriptCore.TaskControl");
            if (tasks == null || control == null)
                return false;
            bool changed = false;
            foreach (var read in tasks.Methods.Where(method => method.HasBody && method.Name == "Read"
                && !method.IsStatic && method.ReturnType.MetadataType == MetadataType.Void
                && method.Parameters.Count == 2
                && method.Parameters[0].ParameterType.FullName == "Sims3.SimIFace.FastStreamReader"
                && method.Parameters[1].ParameterType.FullName == "Sims3.SimIFace.IPersistReader"))
            {
                foreach (var instruction in read.Body.Instructions)
                {
                    var target = instruction.Operand as MethodDefinition;
                    if (instruction.OpCode != OpCodes.Call || target == null || target.DeclaringType != control
                        || target.Name != "GetMethodChecksum" || !target.IsStatic
                        || target.ReturnType.MetadataType != MetadataType.Boolean || target.Parameters.Count != 2
                        || target.Parameters[0].ParameterType.FullName != "System.RuntimeMethodHandle"
                        || target.Parameters[1].ParameterType.FullName != "System.UInt32&")
                        continue;

                    var checksumAddress = instruction.Previous;
                    var handleLoad = checksumAddress == null ? null : checksumAddress.Previous;
                    var entryAddress = handleLoad == null ? null : handleLoad.Previous;
                    var handleStore = entryAddress == null ? null : entryAddress.Previous;
                    var handleGetter = handleStore == null ? null : handleStore.Previous;
                    var methodLoad = handleGetter == null ? null : handleGetter.Previous;
                    var field = handleLoad == null ? null : handleLoad.Operand as FieldReference;
                    var stored = handleStore == null ? null : handleStore.Operand as FieldReference;
                    var getter = handleGetter == null ? null : handleGetter.Operand as MethodReference;
                    var method = methodLoad == null ? null : methodLoad.Operand as VariableDefinition;
                    if (!IsLocalAddress(checksumAddress, "System.UInt32")
                        || field == null || handleLoad.OpCode != OpCodes.Ldfld
                        || field.FieldType.FullName != "System.RuntimeMethodHandle"
                        || !IsLocalAddress(entryAddress, field.DeclaringType.FullName)
                        || stored == null || handleStore.OpCode != OpCodes.Stfld || stored.FullName != field.FullName
                        || getter == null || handleGetter.OpCode != OpCodes.Callvirt || getter.Parameters.Count != 0
                        || getter.FullName != "System.RuntimeMethodHandle System.Reflection.MethodBase::get_MethodHandle()"
                        || method == null || method.VariableType.FullName != "System.Reflection.MethodInfo"
                        || (methodLoad.OpCode != OpCodes.Ldloc && methodLoad.OpCode != OpCodes.Ldloc_S))
                        continue;

                    var helper = typeof(AssemblyRewriter).GetMethod("TryGetSavedMethodChecksum");
                    // Leave initialization of the stock MethodEntry intact for later stack restoration.
                    entryAddress.OpCode = OpCodes.Ldloc;
                    entryAddress.Operand = method;
                    handleLoad.OpCode = OpCodes.Nop;
                    handleLoad.Operand = null;
                    instruction.Operand = module.ImportReference(helper);
                    changed = true;
                }
            }
            return changed;
        }

        // The save writer asks for a frame's method by handle alone. The original runtime answers for
        // a method of a generic type, this one throws and would end the whole save.
        private static bool RedirectMethodHandles(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var calls = module.GetTypes().SelectMany(type => type.Methods).Where(method => method.HasBody)
                .SelectMany(method => method.Body.Instructions)
                .Where(instruction => instruction.OpCode == OpCodes.Call && instruction.Operand is MethodReference
                    && ((MethodReference)instruction.Operand).FullName == "System.Reflection.MethodBase "
                        + "System.Reflection.MethodBase::GetMethodFromHandle(System.RuntimeMethodHandle)")
                .ToArray();
            foreach (var call in calls)
                call.Operand = module.ImportReference(typeof(SavedTaskResume).GetMethod("MethodFromHandle"));
            return calls.Length != 0;
        }

        private static bool IsLocalAddress(Instruction instruction, string type)
        {
            var variable = instruction == null ? null : instruction.Operand as VariableDefinition;
            return variable != null && variable.VariableType.FullName == type
                && (instruction.OpCode == OpCodes.Ldloca || instruction.OpCode == OpCodes.Ldloca_S);
        }

        /// <summary>Computes the legacy checksum for supported managed method bodies.</summary>
        public static bool TryGetSavedMethodChecksum(System.Reflection.MethodBase method, out uint checksum)
        {
            checksum = 0;
            try
            {
                if (method == null)
                    return false;
                if (TaskFrameCapture.TryChecksum(method, out checksum))
                    return true;
                if (SavedTaskLayout.IsDelegateInvoke(method))
                    return SavedTaskLayout.TryDelegateChecksum(method, out checksum);
                var body = method.GetMethodBody();
                return body != null && TryChecksumCil(body.GetILAsByteArray(), out checksum);
            }
            catch (ArgumentException) { return false; }
            catch (InvalidOperationException) { return false; }
            catch (NotSupportedException) { return false; }
            catch (BadImageFormatException) { return false; }
        }

        private static Dictionary<ushort, RuntimeOpCode> GetCilOpcodes()
        {
            var codes = new Dictionary<ushort, RuntimeOpCode>();
            foreach (var field in typeof(RuntimeOpCodes).GetFields(
                System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.Static))
            {
                if (field.FieldType != typeof(RuntimeOpCode))
                    continue;
                var opcode = (RuntimeOpCode)field.GetValue(null);
                if (opcode.OpCodeType != RuntimeOpCodeType.Nternal)
                    codes[unchecked((ushort)opcode.Value)] = opcode;
            }
            return codes;
        }

        internal static bool TryChecksumCil(byte[] il, out uint checksum)
        {
            checksum = 0;
            if (il == null || il.Length == 0)
                return false;

            uint hash = 0x050c5d1e;
            for (int offset = 0; offset < il.Length;)
            {
                int start = offset;
                int operand;
                RuntimeOpCode opcode;
                bool metadataToken;
                if (!TryReadCilInstruction(il, ref offset, out opcode, out operand, out metadataToken))
                    return false;

                // A final isolated opcode is validated but omitted by the legacy checksum.
                if (il.Length - start > 1)
                {
                    int hashEnd = metadataToken ? operand : offset;
                    for (int at = start; at < hashEnd; ++at)
                        hash = unchecked(hash * 0x01000193u) ^ il[at];
                }
            }
            checksum = hash;
            return true;
        }

        internal static bool TryReadCilInstruction(byte[] il, ref int offset,
            out RuntimeOpCode opcode, out int operand, out bool metadataToken)
        {
            opcode = default(RuntimeOpCode);
            operand = 0;
            metadataToken = false;
            ushort key = il[offset++];
            if (key == 0xf0)
                return false;
            if (key == 0xfe)
            {
                if (offset == il.Length)
                    return false;
                key = (ushort)(0xfe00 | il[offset++]);
            }
            if (!cil.TryGetValue(key, out opcode))
                return false;
            int size = CilOperandSize(opcode.OperandType, il, offset, out metadataToken);
            if (size < 0 || size > il.Length - offset
                || (opcode.OpCodeType == RuntimeOpCodeType.Prefix && size == il.Length - offset))
                return false;
            operand = offset;
            offset += size;
            return true;
        }

        public static System.Reflection.MethodBase ResolveCilDispatch(System.Reflection.MethodBase target,
            Type receiver, bool virtualCall)
        {
            var method = target as System.Reflection.MethodInfo;
            if (!virtualCall || method == null || !method.IsVirtual || method.IsFinal)
                return target;
            Type owner = method.DeclaringType;
            if (receiver == null || owner == null || !owner.IsAssignableFrom(receiver))
                return null;
            if (owner.IsInterface)
            {
                var map = receiver.GetInterfaceMap(owner);
                for (int index = 0; index < map.InterfaceMethods.Length; ++index)
                {
                    if (target.MethodHandle.Equals(map.InterfaceMethods[index].MethodHandle))
                        return map.TargetMethods[index];
                }
                return null;
            }

            var slot = method.GetBaseDefinition().MethodHandle;
            const System.Reflection.BindingFlags declared = System.Reflection.BindingFlags.Instance
                | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic
                | System.Reflection.BindingFlags.DeclaredOnly;
            for (Type type = receiver; type != owner; type = type.BaseType)
            {
                foreach (var candidate in type.GetMethods(declared))
                {
                    if (candidate.IsVirtual && slot.Equals(candidate.GetBaseDefinition().MethodHandle))
                        return candidate;
                }
            }
            return target;
        }

        private static int CilOperandSize(RuntimeOperandType type, byte[] il, int offset, out bool metadataToken)
        {
            metadataToken = false;
            switch (type)
            {
                case RuntimeOperandType.InlineNone:
                    return 0;
                case RuntimeOperandType.ShortInlineBrTarget:
                case RuntimeOperandType.ShortInlineI:
                case RuntimeOperandType.ShortInlineVar:
                    return 1;
                case RuntimeOperandType.InlineVar:
                    return 2;
                case RuntimeOperandType.InlineField:
                case RuntimeOperandType.InlineMethod:
                case RuntimeOperandType.InlineSig:
                case RuntimeOperandType.InlineString:
                case RuntimeOperandType.InlineTok:
                case RuntimeOperandType.InlineType:
                    metadataToken = true;
                    return 4;
                case RuntimeOperandType.InlineBrTarget:
                case RuntimeOperandType.InlineI:
                case RuntimeOperandType.ShortInlineR:
                    return 4;
                case RuntimeOperandType.InlineI8:
                case RuntimeOperandType.InlineR:
                    return 8;
                case RuntimeOperandType.InlineSwitch:
                    int remaining = il.Length - offset;
                    if (remaining < 4)
                        return -1;
                    int count = il[offset] | il[offset + 1] << 8 | il[offset + 2] << 16 | il[offset + 3] << 24;
                    return count < 0 || count > (remaining - 4) / 4 ? -1 : 4 + 4 * count;
                default:
                    return -1;
            }
        }

        /// <summary>Verifies and counts redirected type and member tokens in an already loaded image.</summary>
        public static int VerifyRewrite(byte[] rewrittenImage)
        {
            using (var input = new MemoryStream(rewrittenImage, false))
            using (var metadata = AssemblyDefinition.ReadAssembly(input))
            {
                var runtimeModule = FindLoadedAssembly(metadata.Name.FullName, true).ManifestModule;
                string shimName = typeof(AssemblyRewriter).Assembly.GetName().Name;
                int count = 0;
                foreach (var type in metadata.MainModule.GetTypeReferences())
                {
                    if (!IsQueueTypeFrom(type, shimName))
                        continue;
                    if (runtimeModule.ResolveType(type.MetadataToken.ToInt32()) != typeof(PriorityQueue))
                        throw new InvalidOperationException("Redirected token resolved to an unexpected type.");
                    count++;
                }
                foreach (var member in metadata.MainModule.GetMemberReferences())
                {
                    if (!IsQueueTypeFrom(member.DeclaringType, shimName))
                        continue;
                    if (runtimeModule.ResolveMember(member.MetadataToken.ToInt32()).DeclaringType != typeof(PriorityQueue))
                        throw new InvalidOperationException("Redirected token resolved to an unexpected member.");
                    count++;
                }
                return count;
            }
        }

        /// <summary>Resolves and counts the manifest assembly references of a loaded image.</summary>
        public static int VerifyDependencies(byte[] assemblyNameUtf8)
        {
            string name = Encoding.UTF8.GetString(assemblyNameUtf8);
            var references = FindLoadedAssembly(name, false).GetReferencedAssemblies();
            foreach (var reference in references)
                System.Reflection.Assembly.Load(reference);
            return references.Length;
        }

        private static System.Reflection.Assembly FindLoadedAssembly(string identity, bool fullName)
        {
            System.Reflection.Assembly found = null;
            foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                string candidate = fullName ? assembly.FullName : assembly.GetName().Name;
                if (candidate != identity)
                    continue;
                if (found != null)
                    throw new InvalidOperationException("Assembly identity is ambiguous in the runtime.");
                found = assembly;
            }
            if (found == null)
                throw new InvalidOperationException("Assembly is not loaded.");
            return found;
        }

        private static bool IsQueueTypeFrom(TypeReference type, string assemblyName)
        {
            if (type == null)
                return false;
            var scope = type.Scope as AssemblyNameReference;
            return scope != null && scope.Name == assemblyName && type.DeclaringType == null
                && type.Namespace == "Sims3.Collections" && type.Name == "PriorityQueue";
        }

        private static AssemblyNameReference FindOrAddRedirect(ModuleDefinition module)
        {
            var target = AssemblyNameReference.Parse(typeof(AssemblyRewriter).Assembly.FullName);
            AssemblyNameReference existing = null;
            foreach (var reference in module.AssemblyReferences)
            {
                if (reference.Name != target.Name)
                    continue;
                if (reference.FullName != target.FullName)
                    throw new InvalidOperationException("Conflicting compatibility assembly identity.");
                existing = reference;
            }

            if (existing != null)
                return existing;

            module.AssemblyReferences.Add(target);
            return target;
        }
    }
}
