using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>
    /// Routes the two ScriptCore entries of saved task restoration to <see cref="SavedTaskResume"/>.
    /// Gameplay images stay unmodified: saved frames continue in copies of their methods.
    /// </summary>
    internal static class SavedTaskRewrite
    {
        private const string ScriptCore = "ScriptCore";
        private const string Proxy = "ScriptCore.ScriptProxy";
        private const string Context = "ScriptCore.SavedTaskContext";
        private static readonly Dictionary<string, byte[]> images =
            new Dictionary<string, byte[]>(StringComparer.Ordinal);
        private static volatile bool enabled;
        private static bool coreRewritten;
        private static Guid originalCoreMvid;

        internal static bool IsEnabled
        {
            get { return enabled; }
        }

        /// <summary>Enables restoration unless <c>OPENHOOD_RESTORE_SAVED_TASKS=0</c> turns it off.</summary>
        internal static bool Enable()
        {
            if (enabled || Environment.GetEnvironmentVariable("OPENHOOD_RESTORE_SAVED_TASKS") == "0")
                return false;
            enabled = true;
            return true;
        }

        internal static void TrackOriginal(byte[] image, ReaderParameters reader)
        {
            // Assembly signatures also need the original bytes when
            // resuming saved task stacks is disabled.
            SavedTaskLayout.Register(image);
            if (!enabled)
                return;
            using (var stream = new MemoryStream(image, false))
            using (var assembly = AssemblyDefinition.ReadAssembly(stream, reader))
                images[assembly.Name.Name] = image;
        }

        internal static void ClearOriginalImages()
        {
            images.Clear();
        }

        internal static bool Rewrite(ModuleDefinition module, ReaderParameters reader)
        {
            if (!enabled || module.Assembly.Name.Name != ScriptCore)
                return false;
            if (coreRewritten || module.Assembly.Name.HasPublicKey
                || (module.Attributes & ModuleAttributes.StrongNameSigned) != 0)
                throw new InvalidOperationException("Saved task restoration requires an unmodified unsigned ScriptCore.");
            if (originalCoreMvid == Guid.Empty)
                VerifySelectedImage(reader);
            if (module.Mvid != originalCoreMvid)
                throw new InvalidOperationException("The rewritten ScriptCore image differs from the selected original.");
            PatchRestore(FindRestore(module));
            PatchReset(FindReset(module));
            return true;
        }

        internal static void NoteRewritten(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name == ScriptCore)
                coreRewritten = true;
        }

        private static void VerifySelectedImage(ReaderParameters reader)
        {
            byte[] image;
            if (!images.TryGetValue(ScriptCore, out image))
                throw new InvalidOperationException("The original ScriptCore image was not registered.");
            ResolveEventHandler resolve = ResolveReflectionOnly;
            var domain = AppDomain.CurrentDomain;
            domain.ReflectionOnlyAssemblyResolve += resolve;
            try
            {
                var core = Assembly.ReflectionOnlyLoad(image);
                if (core.GetName().Version != new Version(1, 0, 5129, 30674)
                    || OriginalChecksum(core, Proxy, "RestoreSavedTaskContext", Type.EmptyTypes) != 0xb3617769u
                    || OriginalChecksum(core, Context, "Restore", new[] { typeof(ulong) }) != 0xe2a91cceu)
                    throw new InvalidOperationException("The selected ScriptCore does not match saved task restoration.");
                using (var stream = new MemoryStream(image, false))
                using (var assembly = AssemblyDefinition.ReadAssembly(stream, reader))
                {
                    FindRestore(assembly.MainModule);
                    FindReset(assembly.MainModule);
                }
                originalCoreMvid = core.ManifestModule.ModuleVersionId;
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

        /// <summary>
        /// After the original reference patch, a stack is either committed or rejected. The native
        /// context transfer that follows in the original body is not used.
        /// </summary>
        private static void PatchRestore(MethodDefinition method)
        {
            Instruction original = At(method, 0x43, OpCodes.Ldarg_1);
            var il = method.Body.GetILProcessor();
            var rejected = il.Create(OpCodes.Ldc_I4_0);
            il.InsertBefore(original, il.Create(OpCodes.Ldarg_0));
            il.InsertBefore(original, il.Create(OpCodes.Ldarg_1));
            il.InsertBefore(original, il.Create(OpCodes.Call, Helper(method, "TryRestore")));
            il.InsertBefore(original, il.Create(OpCodes.Brfalse, rejected));
            il.InsertBefore(original, il.Create(OpCodes.Ldc_I4_1));
            il.InsertBefore(original, il.Create(OpCodes.Ret));
            il.InsertBefore(original, rejected);
            il.InsertBefore(original, il.Create(OpCodes.Ret));
        }

        /// <summary>A worker that waited for its restore continues the committed stack instead of resetting.</summary>
        private static void PatchReset(MethodDefinition method)
        {
            Instruction original = At(method, 0x1d, OpCodes.Ldarg_0);
            Instruction done = At(method, 0x23, OpCodes.Ret);
            var il = method.Body.GetILProcessor();
            il.InsertBefore(original, il.Create(OpCodes.Ldarg_0));
            il.InsertBefore(original, il.Create(OpCodes.Call, Helper(method, "RunCommitted")));
            il.InsertBefore(original, il.Create(OpCodes.Brtrue, done));
        }
    }
}
