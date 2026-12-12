using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>
    /// Keeps the scripts' sound finished callbacks on the managed side. The native import takes a
    /// <see cref="Delegate"/>, which native code cannot call; its calls are redirected here, and the
    /// native mixer reports each completed sound through one rooted sink.
    /// </summary>
    public static class AudioCallbackBridge
    {
        private const string Import = "Audio_SoundFinishedCallbackImpl";
        private static readonly Dictionary<uint, Delegate> callbacks = new Dictionary<uint, Delegate>();
        private static readonly FinishedSink sink = Deliver;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void FinishedSink(uint soundId, ulong objectId, uint stopReason);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_audio_enable_finished", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(sink)) != 1)
                throw new InvalidOperationException("Unable to initialize the sound callback bridge.");
        }

        /// <summary>
        /// Same effect as the original import: the callback runs once, when the sound with the ID
        /// completes, and is then forgotten. A later registration for the ID replaces it.
        /// </summary>
        public static void Register(uint soundId, Delegate finishedCallback)
        {
            if (soundId == 0 || finishedCallback == null)
                return;
            lock (callbacks)
                callbacks[soundId] = finishedCallback;
        }

        /// <summary>Calls and forgets the callback of a completed sound; a script fault is reported.</summary>
        internal static void Deliver(uint soundId, ulong objectId, uint stopReason)
        {
            Delegate callback;
            lock (callbacks)
            {
                if (!callbacks.TryGetValue(soundId, out callback))
                    return;
                callbacks.Remove(soundId);
            }
            try
            {
                callback.DynamicInvoke(soundId, objectId, stopReason);
            }
            catch (Exception error)
            {
                while (error is TargetInvocationException && error.InnerException != null)
                    error = error.InnerException;
                Console.Error.WriteLine("Sound " + soundId + " finished callback failed in script: "
                    + error.GetType().FullName + ": " + error.Message + Environment.NewLine + error.StackTrace);
            }
        }

        internal static bool Redirect(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var type = module.GetType("ScriptCore.Audio");
            if (type == null)
                return false;
            var import = type.Methods.SingleOrDefault(method => method.Name == Import
                && method.IsStatic && method.IsPInvokeImpl && method.ReturnType.FullName == "System.Void"
                && method.Parameters.Count == 2
                && method.Parameters[0].ParameterType.FullName == "System.UInt32"
                && method.Parameters[1].ParameterType.FullName == "System.Delegate");
            if (import == null)
                return false;
            var calls = type.Methods.Where(method => method.HasBody)
                .SelectMany(method => method.Body.Instructions)
                .Where(instruction => instruction.OpCode == OpCodes.Call
                    && ReferenceEquals(instruction.Operand, import)).ToArray();
            if (calls.Length == 0)
                return false;
            var bridge = module.ImportReference(typeof(AudioCallbackBridge).GetMethod("Register"));
            foreach (var call in calls)
                call.Operand = bridge;
            return true;
        }
    }
}
