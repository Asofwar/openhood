using System;
using System.Linq;
using System.Reflection;
using System.Runtime.ExceptionServices;
using System.Runtime.InteropServices;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>Raises the managed footprint event after a native enable request changes a flag.</summary>
    public static class FootprintBridge
    {
        private const int Absent = 0;
        private const int Changed = 2;
        private static MethodInfo changedEvent;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_enable_footprint", ExactSpelling = true)]
        private static extern int Enable(ulong objectId, uint nameHash, int enable);

        /// <summary>Same result as the original import, followed by World.OnFootprintChanged on a change.</summary>
        public static bool EnableFootprint(ulong objectId, uint nameHash, bool enable)
        {
            int status = Enable(objectId, nameHash, enable ? 1 : 0);
            if (status == Changed)
                RaiseChanged(objectId, nameHash, enable);
            return status != Absent;
        }

        private static void RaiseChanged(ulong objectId, uint nameHash, bool enable)
        {
            if (changedEvent == null)
            {
                var world = Assembly.Load("SimIFace").GetType("Sims3.SimIFace.World", true);
                changedEvent = world.GetMethod("OnFootprintChanged",
                    BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic, null,
                    new[] { typeof(ulong), typeof(uint), typeof(bool) }, null);
                if (changedEvent == null)
                    throw new MissingMethodException("Sims3.SimIFace.World", "OnFootprintChanged");
            }
            try
            {
                changedEvent.Invoke(null, new object[] { objectId, nameHash, enable });
            }
            catch (TargetInvocationException error)
            {
                ExceptionDispatchInfo.Capture(error.InnerException).Throw();
            }
        }

        internal static bool Redirect(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var type = module.GetType("ScriptCore.World");
            if (type == null)
                return false;
            var bridge = typeof(FootprintBridge).GetMethod("EnableFootprint");
            var parameters = bridge.GetParameters().Select(parameter => parameter.ParameterType.FullName);
            var import = type.Methods.SingleOrDefault(method => method.Name == "World_ObjectEnableFootprint"
                && method.IsStatic && method.IsPInvokeImpl && method.ReturnType.FullName == "System.Boolean"
                && method.Parameters.Select(parameter => parameter.ParameterType.FullName).SequenceEqual(parameters));
            if (import == null)
                return false;
            var calls = type.Methods.Where(method => method.Name == "ObjectEnableFootprint" && method.HasBody)
                .SelectMany(method => method.Body.Instructions)
                .Where(instruction => instruction.OpCode == OpCodes.Call
                    && ReferenceEquals(instruction.Operand, import)).ToArray();
            if (calls.Length != 1)
                return false;
            calls[0].Operand = module.ImportReference(bridge);
            return true;
        }
    }
}
