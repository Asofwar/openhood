using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    internal static class SavedTaskRewrite
    {
        private const string ScriptCore = "ScriptCore";
        private const string Gameplay = "Sims3GameplaySystems";
        private const string Proxy = "ScriptCore.ScriptProxy";
        private const string Context = "ScriptCore.SavedTaskContext";
        private const string Pet = "Sims3.Gameplay.Abstracts.MinorPet";
        private const string Sim = "Sims3.Gameplay.Actors.Sim";
        private const string Clock = "Sims3.Gameplay.Utilities.SimClockUtils";
        private const string Simulator = "Sims3.SimIFace.Simulator";
        private static readonly Dictionary<string, byte[]> images =
            new Dictionary<string, byte[]>(StringComparer.Ordinal);
        private static bool enabled;
        private static bool simEnabled;
        private static bool coreRewritten;
        private static bool gameplayRewritten;
        private static Guid originalCoreMvid;
        private static Guid originalGameplayMvid;
        private static Guid originalSimInterfaceMvid;
        private static uint originalPetChecksum;
        private static uint originalSimChecksum;
        private static uint originalInteractionChecksum;

        internal static bool Enable()
        {
            if (enabled || Environment.GetEnvironmentVariable("OPENHOOD_RESTORE_SAVED_TASKS") != "1")
                return false;
            simEnabled = Environment.GetEnvironmentVariable("OPENHOOD_RESTORE_SAVED_SIM_TASKS") == "1";
            enabled = true;
            return true;
        }

        internal static void TrackOriginal(byte[] image, ReaderParameters reader)
        {
            if (!enabled)
                return;
            using (var stream = new MemoryStream(image, false))
            using (var assembly = AssemblyDefinition.ReadAssembly(stream, reader))
                images.Add(assembly.Name.Name, image);
        }

        internal static void ClearOriginalImages()
        {
            images.Clear();
        }

        internal static bool Rewrite(ModuleDefinition module, ReaderParameters reader)
        {
            string name = module.Assembly.Name.Name;
            if (!enabled || (name != ScriptCore && name != Gameplay))
                return false;
            if ((name == ScriptCore ? coreRewritten : gameplayRewritten) || module.Assembly.Name.HasPublicKey
                || (module.Attributes & ModuleAttributes.StrongNameSigned) != 0)
                throw new InvalidOperationException("The saved task continuation requires an unmodified unsigned image.");
            if (originalPetChecksum == 0)
                VerifySelectedImages(reader);
            if (name == ScriptCore)
            {
                if (module.Mvid != originalCoreMvid)
                    throw new InvalidOperationException("The rewritten ScriptCore image differs from the selected original.");
                var restore = FindRestore(module);
                var reset = FindReset(module);
                PatchRestore(restore);
                PatchReset(reset);
            }
            else
            {
                if (module.Mvid != originalGameplayMvid)
                    throw new InvalidOperationException("The rewritten gameplay image differs from the selected original.");
                var simulate = FindPet(module);
                VerifyPetEntry(simulate);
                if (simEnabled)
                {
                    var sim = FindMethod(module, Sim, "Simulate", "System.Void");
                    var interaction = FindMethod(module, Sim, "DoInteraction", "System.Void");
                    VerifySimEntries(sim, interaction);
                    PatchSim(sim);
                    PatchInteraction(interaction);
                }
                PatchPet(simulate);
            }
            return true;
        }

        internal static void NoteRewritten(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name == ScriptCore)
                coreRewritten = true;
            else
                gameplayRewritten = true;
        }

        private static bool IsPatchedMethod(MethodBase method, string type, string name)
        {
            var info = method as MethodInfo;
            return gameplayRewritten && info != null && info.DeclaringType != null
                && info.DeclaringType.FullName == type && info.Name == name
                && !info.IsStatic && info.ReturnType == typeof(void) && info.GetParameters().Length == 0
                && !info.Module.Assembly.ReflectionOnly && info.Module.Assembly.GetName().Name == Gameplay
                && info.Module.ModuleVersionId == originalGameplayMvid;
        }

        internal static bool IsPatchedPet(MethodBase method)
        {
            return IsPatchedMethod(method, Pet, "Simulate");
        }

        internal static bool IsPatchedSim(MethodBase method)
        {
            return simEnabled && IsPatchedMethod(method, Sim, "Simulate");
        }

        internal static bool IsPatchedInteraction(MethodBase method)
        {
            return simEnabled && IsPatchedMethod(method, Sim, "DoInteraction");
        }

        internal static bool TryGetOriginalChecksum(MethodBase method, out uint checksum)
        {
            checksum = IsPatchedPet(method) ? originalPetChecksum
                : IsPatchedSim(method) ? originalSimChecksum
                : IsPatchedInteraction(method) ? originalInteractionChecksum : 0;
            return checksum != 0;
        }

        internal static bool IsOriginalPetSleep(MethodBase caller, MethodBase child)
        {
            // Both the original call operand and the checked executable target are in this module.
            var method = child as MethodInfo;
            return method != null && method.Module.Equals(caller.Module) && method.DeclaringType != null
                && method.DeclaringType.FullName == Clock && method.Name == "SleepForNSimMinutes"
                && method.IsStatic && method.ReturnType == typeof(void)
                && method.GetParameters().Select(arg => arg.ParameterType).SequenceEqual(new[] { typeof(float) });
        }

        internal static bool HasOriginalSimSleepAnchor(MethodBase caller, MethodBase sleep, uint legacyWord)
        {
            var method = sleep as MethodInfo;
            return (legacyWord == 493 || legacyWord == 498) && IsPatchedInteraction(caller)
                && method != null && method.DeclaringType != null && method.DeclaringType.FullName == Simulator
                && method.Name == "Sleep" && method.IsStatic && method.ReturnType == typeof(void)
                && method.Module.Assembly.GetName().Name == "SimIFace"
                && !method.Module.Assembly.ReflectionOnly && method.Module.ModuleVersionId == originalSimInterfaceMvid
                && method.GetParameters().Select(arg => arg.ParameterType).SequenceEqual(new[] { typeof(uint) });
        }

        private static void VerifySelectedImages(ReaderParameters reader)
        {
            ResolveEventHandler resolve = ResolveReflectionOnly;
            var domain = AppDomain.CurrentDomain;
            domain.ReflectionOnlyAssemblyResolve += resolve;
            try
            {
                var core = Assembly.ReflectionOnlyLoad(images[ScriptCore]);
                var gameplay = Assembly.ReflectionOnlyLoad(images[Gameplay]);
                if (core.GetName().Version != new Version(1, 0, 5129, 30674)
                    || OriginalChecksum(core, Proxy, "Simulate", Type.EmptyTypes) != 0xcf53c950u
                    || OriginalChecksum(core, Proxy, "RestoreSavedTaskContext", Type.EmptyTypes) != 0xb3617769u
                    || OriginalChecksum(core, Context, "Restore", new[] { typeof(ulong) }) != 0xe2a91cceu
                    || OriginalChecksum(gameplay, Clock, "SleepForNSimMinutes", new[] { typeof(float) }) != 0x147f135eu)
                    throw new InvalidOperationException("The selected images do not match the saved task continuation.");
                uint checksum = OriginalChecksum(gameplay, Pet, "Simulate", Type.EmptyTypes);
                if (checksum != 0x034b5ca9u)
                    throw new InvalidOperationException("The original MinorPet task does not match the saved continuation.");

                uint simChecksum = 0;
                uint interactionChecksum = 0;
                Guid simInterfaceMvid = Guid.Empty;
                if (simEnabled)
                {
                    simChecksum = OriginalChecksum(gameplay, Sim, "Simulate", Type.EmptyTypes);
                    interactionChecksum = OriginalChecksum(gameplay, Sim, "DoInteraction", Type.EmptyTypes);
                    if (simChecksum != 0x9903a1f5u || interactionChecksum != 0xacc272a8u)
                        throw new InvalidOperationException("The original Sim task does not match the saved continuation.");
                    simInterfaceMvid = Assembly.ReflectionOnlyLoad(images["SimIFace"]).ManifestModule.ModuleVersionId;
                }

                // Verify both images before beginning the first rewrite.
                using (var coreStream = new MemoryStream(images[ScriptCore], false))
                using (var coreImage = AssemblyDefinition.ReadAssembly(coreStream, reader))
                using (var gameStream = new MemoryStream(images[Gameplay], false))
                using (var gameImage = AssemblyDefinition.ReadAssembly(gameStream, reader))
                {
                    FindRestore(coreImage.MainModule);
                    FindReset(coreImage.MainModule);
                    VerifyPetEntry(FindPet(gameImage.MainModule));
                    if (simEnabled)
                        VerifySimEntries(FindMethod(gameImage.MainModule, Sim, "Simulate", "System.Void"),
                            FindMethod(gameImage.MainModule, Sim, "DoInteraction", "System.Void"));
                }
                originalCoreMvid = core.ManifestModule.ModuleVersionId;
                originalGameplayMvid = gameplay.ManifestModule.ModuleVersionId;
                originalSimInterfaceMvid = simInterfaceMvid;
                originalSimChecksum = simChecksum;
                originalInteractionChecksum = interactionChecksum;
                originalPetChecksum = checksum;
            }
            finally
            {
                domain.ReflectionOnlyAssemblyResolve -= resolve;
            }
        }

        private static Assembly ResolveReflectionOnly(object ignored, ResolveEventArgs args)
        {
            byte[] image;
            return images.TryGetValue(new AssemblyName(args.Name).Name, out image)
                ? Assembly.ReflectionOnlyLoad(image) : Assembly.ReflectionOnlyLoad(args.Name);
        }

        private static uint OriginalChecksum(Assembly assembly, string type, string name, Type[] parameters)
        {
            const BindingFlags flags = BindingFlags.Public | BindingFlags.NonPublic
                | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly;
            var method = assembly.GetType(type, true).GetMethod(name, flags, null, parameters, null);
            uint checksum;
            if (!AssemblyRewriter.TryGetSavedMethodChecksum(method, out checksum))
                throw new InvalidOperationException("The selected task body cannot be verified: " + type + "." + name);
            return checksum;
        }

        private static MethodDefinition FindRestore(ModuleDefinition module)
        {
            var method = FindMethod(module, Context, "Restore", "System.Boolean", "System.UInt64");
            Instruction at = At(method, 0x43, OpCodes.Ldarg_1);
            if (method.Body.HasExceptionHandlers || at.Previous.OpCode != OpCodes.Blt_S
                || !IsCall(At(method, 0x4a, OpCodes.Call), "ScriptCore.TaskControl", "SetTaskContext",
                    "System.Boolean", "System.UInt64", "ScriptCore.TaskContext&"))
                throw new InvalidOperationException("The saved task restoration entry is unavailable.");
            return method;
        }

        private static MethodDefinition FindReset(ModuleDefinition module)
        {
            var method = FindMethod(module, Proxy, "RestoreSavedTaskContext", "System.Void");
            if (method.Body.HasExceptionHandlers || !IsCall(At(method, 0x18, OpCodes.Call),
                    "Sims3.SimIFace.Simulator", "Sleep", "System.Void", "System.UInt32")
                || !IsCall(At(method, 0x1e, OpCodes.Call), Proxy, "OnReset", "System.Void"))
                throw new InvalidOperationException("The saved proxy wait and reset entry is unavailable.");
            At(method, 0x17, OpCodes.Ldc_I4_M1);
            At(method, 0x1d, OpCodes.Ldarg_0);
            At(method, 0x23, OpCodes.Ret);
            return method;
        }

        private static MethodDefinition FindPet(ModuleDefinition module)
        {
            return FindMethod(module, Pet, "Simulate", "System.Void");
        }

        private static void VerifyPetEntry(MethodDefinition method)
        {
            var body = method.Body;
            Instruction entry = body.Instructions[0];
            Instruction call = At(method, 0x58, OpCodes.Call);
            Instruction resume = At(method, 0x5d, OpCodes.Br_S);
            if (body.ExceptionHandlers.Count != 1 || body.ExceptionHandlers[0].TryStart != entry
                || body.ExceptionHandlers[0].TryEnd != resume.Next
                || body.ExceptionHandlers[0].HandlerType != ExceptionHandlerType.Catch
                || body.ExceptionHandlers[0].CatchType.FullName != "Sims3.SimIFace.ResetException"
                || !body.InitLocals || body.Variables.Count != 2
                || body.Variables[0].VariableType.FullName != "Sims3.Gameplay.Utilities.DateAndTime"
                || !IsCall(call, Clock, "SleepForNSimMinutes", "System.Void", "System.Single")
                || body.Instructions.Count(loc => IsCall(loc, Clock, "SleepForNSimMinutes",
                    "System.Void", "System.Single")) != 1)
                throw new InvalidOperationException("The saved MinorPet continuation cannot enter its original try region.");
        }

        private static void VerifySimEntries(MethodDefinition simulate, MethodDefinition interaction)
        {
            Instruction receiver = At(simulate, 0x1b, OpCodes.Ldarg_0);
            Instruction call = At(simulate, 0x1c, OpCodes.Call);
            Instruction loop = At(simulate, 0x21, OpCodes.Br_S);
            if (simulate.Body.HasExceptionHandlers || simulate.Body.HasVariables || interaction.Body.HasExceptionHandlers
                || receiver.Next != call || call.Next != loop || loop.Operand != At(simulate, 0x0b, OpCodes.Ldsfld)
                || !ReferenceEquals(call.Operand, interaction))
                throw new InvalidOperationException("The saved Sim interaction call cannot be continued.");

            Instruction first = At(interaction, 0x2c5, OpCodes.Call);
            Instruction second = At(interaction, 0x2d0, OpCodes.Call);
            if (first.Next != At(interaction, 0x2ca, OpCodes.Ret)
                || second.Next != At(interaction, 0x2d5, OpCodes.Ret)
                || !IsCall(first, Simulator, "Sleep", "System.Void", "System.UInt32")
                || !IsCall(second, Simulator, "Sleep", "System.Void", "System.UInt32"))
                throw new InvalidOperationException("The saved Sim sleep return locations differ.");
        }

        private static MethodDefinition FindMethod(ModuleDefinition module, string type, string name,
            string result, params string[] parameters)
        {
            var owner = module.GetType(type);
            var method = owner == null ? null : owner.Methods.SingleOrDefault(candidate =>
                candidate.HasBody && !candidate.IsStatic && Signature(candidate, name, result, parameters));
            if (method == null)
                throw new InvalidOperationException("The saved task method is unavailable: " + type + "." + name);
            return method;
        }

        private static bool Signature(MethodReference method, string name, string result, string[] parameters)
        {
            return method.Name == name && method.ReturnType.FullName == result
                && method.Parameters.Select(arg => arg.ParameterType.FullName).SequenceEqual(parameters);
        }

        private static bool IsCall(Instruction instruction, string type, string name, string result,
            params string[] parameters)
        {
            var method = instruction.OpCode == OpCodes.Call ? instruction.Operand as MethodReference : null;
            return method != null && method.DeclaringType.FullName == type && Signature(method, name, result, parameters);
        }

        private static Instruction At(MethodDefinition method, int offset, OpCode opcode)
        {
            var instruction = method.Body.Instructions.SingleOrDefault(item => item.Offset == offset);
            if (instruction == null || instruction.OpCode != opcode)
                throw new InvalidOperationException("The saved task instruction differs: " + method.FullName);
            return instruction;
        }

        private static MethodReference Helper(MethodDefinition method, string name)
        {
            return method.Module.ImportReference(typeof(SavedTaskResume).GetMethod(name));
        }

        private static void PatchRestore(MethodDefinition method)
        {
            Instruction original = At(method, 0x43, OpCodes.Ldarg_1);
            var il = method.Body.GetILProcessor();
            il.InsertBefore(original, il.Create(OpCodes.Ldarg_0));
            il.InsertBefore(original, il.Create(OpCodes.Ldarg_1));
            il.InsertBefore(original, il.Create(OpCodes.Call, Helper(method, "TryRestore")));
            il.InsertBefore(original, il.Create(OpCodes.Brfalse, original));
            il.InsertBefore(original, il.Create(OpCodes.Ldc_I4_1));
            il.InsertBefore(original, il.Create(OpCodes.Ret));
        }

        private static void PatchReset(MethodDefinition method)
        {
            Instruction original = At(method, 0x1d, OpCodes.Ldarg_0);
            Instruction done = At(method, 0x23, OpCodes.Ret);
            var il = method.Body.GetILProcessor();
            il.InsertBefore(original, il.Create(OpCodes.Ldarg_0));
            il.InsertBefore(original, il.Create(OpCodes.Call, Helper(method, "HasCommittedResume")));
            il.InsertBefore(original, il.Create(OpCodes.Brtrue, done));
        }

        private static void PatchPet(MethodDefinition method)
        {
            var body = method.Body;
            Instruction original = body.Instructions[0];
            Instruction resume = At(method, 0x5d, OpCodes.Br_S);
            var il = body.GetILProcessor();
            var saved = new VariableDefinition(method.Module.TypeSystem.Object);
            body.Variables.Add(saved);
            var entry = il.Create(OpCodes.Ldarg_0);
            il.InsertBefore(original, entry);
            il.InsertBefore(original, il.Create(OpCodes.Call, Helper(method, "TakeMinorPetDate")));
            il.InsertBefore(original, il.Create(OpCodes.Stloc, saved));
            il.InsertBefore(original, il.Create(OpCodes.Ldloc, saved));
            il.InsertBefore(original, il.Create(OpCodes.Brfalse, original));
            il.InsertBefore(original, il.Create(OpCodes.Ldloc, saved));
            il.InsertBefore(original, il.Create(OpCodes.Unbox_Any, body.Variables[0].VariableType));
            il.InsertBefore(original, il.Create(OpCodes.Stloc_0));
            il.InsertBefore(original, il.Create(OpCodes.Br, resume));
            body.ExceptionHandlers[0].TryStart = entry;
        }

        private static void PatchSim(MethodDefinition method)
        {
            Instruction original = method.Body.Instructions[0];
            Instruction receiver = At(method, 0x1b, OpCodes.Ldarg_0);
            var il = method.Body.GetILProcessor();
            il.InsertBefore(original, il.Create(OpCodes.Ldarg_0));
            il.InsertBefore(original, il.Create(OpCodes.Call, Helper(method, "HasSimResume")));
            il.InsertBefore(original, il.Create(OpCodes.Brtrue, receiver));
        }

        private static void PatchInteraction(MethodDefinition method)
        {
            Instruction original = method.Body.Instructions[0];
            var targets = new[] { original, At(method, 0x2ca, OpCodes.Ret), At(method, 0x2d5, OpCodes.Ret) };
            var il = method.Body.GetILProcessor();
            il.InsertBefore(original, il.Create(OpCodes.Ldarg_0));
            il.InsertBefore(original, il.Create(OpCodes.Call, Helper(method, "TakeSimResume")));
            il.InsertBefore(original, il.Create(OpCodes.Switch, targets));
        }
    }
}
