using System;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>
    /// Keeps the scripts' sound event modifiers on the managed side. The native import takes four
    /// <see cref="Delegate"/> values, which native code cannot call; its calls are redirected here,
    /// and the native mixer asks one rooted sink to apply a modifier to an object sound's name.
    /// </summary>
    public static class AudioModifierBridge
    {
        private const string Import = "Audio_SetEventModifiersImpl";
        private const int NameBuffer = 128;
        private const uint Sim = 1;
        private const uint Skill = 2;
        private const uint Quality = 3;

        private static readonly object gate = new object();
        private static Delegate simModifier;
        private static Delegate skillModifier;
        private static Delegate qualityModifier;
        private static Delegate materialModifier;
        private static readonly ModifierSink sink = Modify;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ModifierSink(uint kind, ulong objectId, IntPtr name, IntPtr skillName,
            out float age, out float voicePitch, out uint flags);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_audio_enable_modifiers", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(sink)) != 1)
                throw new InvalidOperationException("Unable to initialize the sound modifier bridge.");
        }

        /// <summary>
        /// Same effect as the original import: the modifiers are kept for later object sounds. A null
        /// argument (as at shutdown) leaves the registered modifier in place.
        /// </summary>
        public static void Register(Delegate sim, Delegate skill, Delegate quality, Delegate material)
        {
            lock (gate)
            {
                simModifier = sim ?? simModifier;
                skillModifier = skill ?? skillModifier;
                qualityModifier = quality ?? qualityModifier;
                materialModifier = material ?? materialModifier;
            }
        }

        /// <summary>
        /// Applies one modifier to the NUL-terminated ASCII name in the native buffer and writes the
        /// result back, narrowed to single bytes and cut to 127 characters. The sim modifier also
        /// reports the sim's age, voice pitch and creature flags. Answers 1 when a modifier ran; a
        /// script fault is reported and leaves the name as it was.
        /// </summary>
        internal static int Modify(uint kind, ulong objectId, IntPtr name, IntPtr skillName,
            out float age, out float voicePitch, out uint flags)
        {
            age = 0f;
            voicePitch = 0f;
            flags = 0u;
            Delegate modifier;
            lock (gate)
                modifier = kind == Sim ? simModifier : kind == Skill ? skillModifier
                    : kind == Quality ? qualityModifier : null;
            if (modifier == null || name == IntPtr.Zero)
                return 0;
            string text = Marshal.PtrToStringAnsi(name) ?? string.Empty;
            object[] arguments;
            if (kind == Sim)
                arguments = new object[] { objectId, text, 0f, 0f, 0u };
            else if (kind == Skill)
                arguments = new object[] { objectId, text, Marshal.PtrToStringAnsi(skillName) ?? string.Empty, 0 };
            else
                arguments = new object[] { objectId, text, 0 };
            try
            {
                modifier.DynamicInvoke(arguments);
            }
            catch (Exception error)
            {
                while (error is TargetInvocationException && error.InnerException != null)
                    error = error.InnerException;
                Console.Error.WriteLine("Sound modifier failed in script for " + text + ": "
                    + error.GetType().FullName + ": " + error.Message + Environment.NewLine + error.StackTrace);
                return 0;
            }
            if (kind == Sim)
            {
                age = arguments[2] is float ? (float)arguments[2] : 0f;
                voicePitch = arguments[3] is float ? (float)arguments[3] : 0f;
                flags = arguments[4] is uint ? (uint)arguments[4] : 0u;
            }
            string result = arguments[1] as string ?? string.Empty;
            int length = Math.Min(result.Length, NameBuffer - 1);
            for (int i = 0; i < length; i++)
                Marshal.WriteByte(name, i, unchecked((byte)result[i]));
            Marshal.WriteByte(name, length, 0);
            return 1;
        }

        internal static bool Redirect(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var type = module.GetType("ScriptCore.Audio");
            if (type == null)
                return false;
            var import = type.Methods.SingleOrDefault(method => method.Name == Import
                && method.PInvokeInfo != null && method.PInvokeInfo.EntryPoint == Import
                && method.IsStatic && method.IsPInvokeImpl && method.ReturnType.FullName == "System.Void"
                && method.Parameters.Count == 4
                && method.Parameters.All(parameter => parameter.ParameterType.FullName == "System.Delegate"));
            if (import == null)
                return false;
            var calls = type.Methods.Where(method => method.HasBody)
                .SelectMany(method => method.Body.Instructions)
                .Where(instruction => instruction.OpCode == OpCodes.Call
                    && ReferenceEquals(instruction.Operand, import)).ToArray();
            if (calls.Length == 0)
                return false;
            var bridge = module.ImportReference(typeof(AudioModifierBridge).GetMethod("Register"));
            foreach (var call in calls)
                call.Operand = bridge;
            return true;
        }
    }
}
