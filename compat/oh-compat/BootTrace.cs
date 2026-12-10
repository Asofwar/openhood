using System;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text;

namespace OpenHood.Compat
{
    /// <summary>Invokes the observed managed startup entry points and reports the first fault.</summary>
    public static class BootTrace
    {
        private const int StackLimit = 2048;
        private const int InitialTickDispatchLimit = 64;

        public static byte[] Run()
        {
            try
            {
                Stage("bind managed task registration");
                ManagedTaskBridge.EnableLegacyRegistration();

                Assembly scriptCore = Assembly.Load("ScriptCore");
                Construct(scriptCore, "ScriptCore.Simulator");
                Construct(scriptCore, "ScriptCore.NameGuidMapService");
                Construct(scriptCore, "ScriptCore.GameUtils");
                Construct(scriptCore, "ScriptCore.CameraController");
                Construct(scriptCore, "ScriptCore.LoadSaveManager");
                Construct(scriptCore, "ScriptCore.OnlineFeatures");
                Construct(scriptCore, "ScriptCore.SocialFeatures");
                Construct(scriptCore, "ScriptCore.UIManager");
                Construct(scriptCore, "ScriptCore.World");
                Stage("ScriptCore.StopWatch factory");
                RuntimeHelpers.RunClassConstructor(
                    scriptCore.GetType("ScriptCore.StopWatch", true).TypeHandle);
                Assembly gameplay = Assembly.Load("Sims3GameplaySystems");
                Construct(gameplay, "Sims3.Gameplay.Gameflow");

                Assembly simInterface = Assembly.Load("SimIFace");
                Invoke(simInterface, "Sims3.SimIFace.Simulator", "OnPostInit");
                Invoke(simInterface, "Sims3.SimIFace.World", "OnStartupApp");
                Stage("dispatch startup tasks at tick zero");
                int dispatched = ManagedTaskBridge.AdvanceAtMost(0, InitialTickDispatchLimit);
                if (dispatched == InitialTickDispatchLimit)
                {
                    return Encoding.UTF8.GetBytes(
                        "Startup dispatch limit reached at game tick 0 (" + InitialTickDispatchLimit
                        + " worker permits). See the sleep calls in the native trace.");
                }

                return new byte[0];
            }
            catch (Exception error)
            {
                Exception cause = error.GetBaseException();
                string stack = cause.StackTrace ?? string.Empty;
                if (stack.Length > StackLimit)
                    stack = stack.Substring(0, StackLimit) + "\n...";
                string report = cause.GetType().FullName + ": " + cause.Message;
                if (stack.Length != 0)
                    report += "\n" + stack;
                return Encoding.UTF8.GetBytes(report);
            }
        }

        private static void Construct(Assembly assembly, string name)
        {
            Stage(name + " constructor");
            Activator.CreateInstance(assembly.GetType(name, true));
            ManagedTaskBridge.CheckFailures();
        }

        private static void Invoke(Assembly assembly, string typeName, string methodName)
        {
            Stage(typeName + "." + methodName);
            Type type = assembly.GetType(typeName, true);
            const BindingFlags flags = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;
            MethodInfo method = type.GetMethod(methodName, flags, null, Type.EmptyTypes, null);
            if (method == null || method.ReturnType != typeof(void))
                throw new MissingMethodException(type.FullName, methodName + "()");
            method.Invoke(null, null);
            ManagedTaskBridge.CheckFailures();
        }

        private static void Stage(string name)
        {
            Console.Out.WriteLine("BOOT_STAGE\t" + name);
            Console.Out.Flush();
        }
    }
}
