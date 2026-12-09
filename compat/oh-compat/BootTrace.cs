using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace OpenHood.Compat
{
    /// <summary>Invokes the observed managed startup entry points and reports the first fault.</summary>
    public static class BootTrace
    {
        private const int StackLimit = 2048;
        private const int InitialTickDispatchLimit = 64;
        private const int StartupTicks = 8;
        private const byte StartupComplete = 1;
        private const byte EnterNotInWorld = 2;
        private static readonly ReadSavedObjects savedObjectReader = ReadObjects;
        private static MethodInfo beginLoadObjects;
        private static Exception savedObjectReadFailure;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ReadSavedObjects(uint streamHandle, int householdRecord,
            ulong householdId, ulong lotId, IntPtr memberIds, int memberCount);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_boot_take_events", ExactSpelling = true)]
        private static extern byte TakeNativeEvents();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_load_status", ExactSpelling = true)]
        private static extern int WorldLoadStatus();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "LoadSaveManager_CreateLoadSaveFileInfo_Impl",
            CharSet = CharSet.Unicode, ExactSpelling = true)]
        private static extern uint CreateLoadSaveFileInfo([MarshalAs(UnmanagedType.LPWStr)] string slot);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "LoadSaveManager_LoadGame_Impl",
            ExactSpelling = true)]
        [return: MarshalAs(UnmanagedType.I1)]
        private static extern bool LoadGame(uint handle);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "LoadSaveManager_ReleaseLoadSaveFileInfoHandle_Impl",
            ExactSpelling = true)]
        [return: MarshalAs(UnmanagedType.I1)]
        private static extern bool ReleaseLoadSaveFileInfo(uint handle);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_object_reader", ExactSpelling = true)]
        private static extern int EnableSavedObjectReader(IntPtr callback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_profile_start", ExactSpelling = true)]
        private static extern int StartProfile();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_profile_connected", ExactSpelling = true)]
        private static extern int ProfileConnected();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_profile_workload", ExactSpelling = true)]
        private static extern void ProfileWorkload(byte active);

        public static byte[] Run()
        {
            try
            {
                bool profile = Environment.GetEnvironmentVariable("OPENHOOD_BOOT_PROFILE") == "1";
                if (!profile)
                    return RunStartup();

                WaitForProfile();
                ProfileWorkload(1);
                byte[] report;
                try
                {
                    report = RunStartup();
                }
                finally
                {
                    ProfileWorkload(0);
                }
                FinishProfile();
                return report;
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

        private static byte[] RunStartup()
        {
            Stage("mount installed resources for managed lookups");
            ResourceBridge.Enable();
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
            Construct(scriptCore, "ScriptCore.CASUtils");
            Construct(scriptCore, "ScriptCore.DeviceConfig");
            Construct(scriptCore, "ScriptCore.Audio");
            Construct(scriptCore, "ScriptCore.VideoRecorder");
            Stage("ScriptCore.StopWatch factory");
            RuntimeHelpers.RunClassConstructor(
                scriptCore.GetType("ScriptCore.StopWatch", true).TypeHandle);
            Assembly gameplay = Assembly.Load("Sims3GameplaySystems");
            Construct(gameplay, "Sims3.Gameplay.Gameflow");

            Assembly simInterface = Assembly.Load("SimIFace");
            Invoke(simInterface, "Sims3.SimIFace.Simulator", "OnPostInit");
            if (!string.IsNullOrEmpty(Environment.GetEnvironmentVariable("OPENHOOD_BOOT_SAVE")))
                return CheckSelectedSave(scriptCore);
            bool startupSent = false;
            for (long tick = 0; tick < StartupTicks; ++tick)
            {
                Stage("dispatch startup tasks at game tick " + tick);
                int dispatched = ManagedTaskBridge.AdvanceAtMost(tick, InitialTickDispatchLimit);
                ResourceBridge.CheckFailures();
                int worldStatus = WorldLoadStatus();
                if (worldStatus == 1)
                    return new byte[0];
                if (worldStatus < 0)
                    throw new InvalidOperationException("Unable to open the requested world package.");
                if (dispatched == InitialTickDispatchLimit)
                {
                    return Encoding.UTF8.GetBytes(
                        "Startup dispatch limit reached at game tick " + tick + " ("
                        + InitialTickDispatchLimit + " worker permits). See the native trace.");
                }
                byte events = TakeNativeEvents();
                if ((events & StartupComplete) != 0 && !startupSent)
                {
                    Invoke(simInterface, "Sims3.SimIFace.World", "OnStartupApp");
                    startupSent = true;
                }
                if ((events & EnterNotInWorld) != 0)
                    Invoke(simInterface, "Sims3.SimIFace.World", "OnEnterNotInWorld");
            }

            if (!string.IsNullOrEmpty(Environment.GetEnvironmentVariable("OPENHOOD_BOOT_WORLD")))
            {
                return Encoding.UTF8.GetBytes(
                    "The selected world was not requested within the startup trace horizon.");
            }
            return new byte[0];
        }

        private static byte[] CheckSelectedSave(Assembly scriptCore)
        {
            Construct(scriptCore, "ScriptCore.StreamHost");
            Type manager = scriptCore.GetType("ScriptCore.LoadSaveManager", true);
            beginLoadObjects = manager.GetMethod("BeginLoadObjects",
                BindingFlags.Static | BindingFlags.NonPublic, null,
                new[] { typeof(uint), typeof(uint) }, null);
            if (beginLoadObjects == null || beginLoadObjects.ReturnType != typeof(void))
                throw new MissingMethodException(manager.FullName, "BeginLoadObjects(uint, uint)");
            if (EnableSavedObjectReader(Marshal.GetFunctionPointerForDelegate(savedObjectReader)) != 1)
                throw new InvalidOperationException("Unable to initialize the saved object reader.");

            Stage("open selected save through LoadSaveManager");
            uint handle = CreateLoadSaveFileInfo("openhood-explicit-slot");
            if (handle == 0)
                return Encoding.UTF8.GetBytes("LoadSaveManager could not open the selected save.");

            try
            {
                if (LoadGame(handle))
                    return new byte[0];
                if (savedObjectReadFailure != null)
                    throw new InvalidOperationException("The managed saved object reader stopped.", savedObjectReadFailure);
                return Encoding.UTF8.GetBytes(
                    "LoadGame did not restore the active family.");
            }
            finally
            {
                if (!ReleaseLoadSaveFileInfo(handle))
                    throw new InvalidOperationException("LoadSaveManager could not release the selected save.");
            }
        }

        private static int ReadObjects(uint streamHandle, int householdRecord, ulong householdId,
            ulong lotId, IntPtr memberIds, int memberCount)
        {
            try
            {
                Stage("read saved script objects through LoadSaveManager.BeginLoadObjects");
                // Native object restoration is still unavailable. Zero is an invalid native reader.
                beginLoadObjects.Invoke(null, new object[] { streamHandle, 0u });
                VerifyHousehold(householdRecord, householdId, lotId, memberIds, memberCount);
                return 1;
            }
            catch (Exception error)
            {
                savedObjectReadFailure = error;
                return 0;
            }
        }

        private static void VerifyHousehold(int record, ulong householdId, ulong lotId,
            IntPtr memberIds, int memberCount)
        {
            var readerField = beginLoadObjects.DeclaringType.GetField("mObjectGroupReader",
                BindingFlags.Static | BindingFlags.NonPublic);
            if (readerField == null)
                throw new MissingFieldException("ScriptCore.LoadSaveManager", "mObjectGroupReader");
            object reader = readerField.GetValue(null);
            if (reader == null)
                throw new InvalidOperationException("The saved object graph is unavailable.");
            Type type = reader.GetType();
            var count = type.GetProperty("Count", typeof(int));
            var item = type.GetMethod("get_Item", new[] { typeof(int) });
            if (count == null || item == null || record < 0 || record >= (int)count.GetValue(reader, null))
                throw new InvalidOperationException("The saved household record is unavailable in the managed reader.");

            object household = item.Invoke(reader, new object[] { record });
            if (household == null || household.GetType().FullName != "Sims3.Gameplay.CAS.Household"
                || !Equals(ReadField(household, "mHouseholdId"), householdId)
                || !Equals(ReadField(household, "mLotId"), lotId))
                throw new InvalidOperationException("The managed household identity does not match the selected save.");

            object holder = ReadField(household, "mMembers");
            IList members = ReadField(holder, "mAllSimDescriptions") as IList;
            if (members == null || members.Count != memberCount)
                throw new InvalidOperationException("The managed household member count does not match the selected save.");
            var expected = new HashSet<ulong>();
            for (int index = 0; index < memberCount; ++index)
                expected.Add(unchecked((ulong)Marshal.ReadInt64(memberIds, checked(index * sizeof(ulong)))));
            foreach (object member in members)
            {
                object identity = ReadField(member, "mSimDescriptionId");
                if (!(identity is ulong) || !expected.Remove((ulong)identity)
                    || !ReferenceEquals(ReadField(member, "mHousehold"), household))
                    throw new InvalidOperationException("The managed household member links do not match the selected save.");
            }
            Stage("verified the saved household and members in the managed object graph");
        }

        private static object ReadField(object owner, string name)
        {
            const BindingFlags flags = BindingFlags.DeclaredOnly | BindingFlags.Instance
                | BindingFlags.Public | BindingFlags.NonPublic;
            for (Type type = owner == null ? null : owner.GetType(); type != null; type = type.BaseType)
            {
                FieldInfo field = type.GetField(name, flags);
                if (field != null)
                    return field.GetValue(owner);
            }
            throw new InvalidOperationException("A required managed household field is unavailable: " + name);
        }

        private static void WaitForProfile()
        {
            Stage("wait for Tracy capture");
            try
            {
                if (StartProfile() != 1)
                    throw new InvalidOperationException("Rebuild the generated native DLL with -p oh-scriptcore --features tracy.");

                Stopwatch timeout = Stopwatch.StartNew();
                while (timeout.ElapsedMilliseconds < 10000)
                {
                    if (ProfileConnected() == 1)
                    {
                        Stage("Tracy capture connected");
                        return;
                    }
                    Thread.Sleep(25);
                }
                throw new TimeoutException("No Tracy capture connected within 10 seconds.");
            }
            catch (EntryPointNotFoundException)
            {
                throw new EntryPointNotFoundException(
                    "The profiling entry points are missing. Build the native bridge with -p oh-scriptcore --features tracy.");
            }
        }

        private static void FinishProfile()
        {
            if (ProfileConnected() != 1)
                throw new InvalidOperationException("Tracy disconnected before startup finished.");

            // Give the collector time to disconnect normally and drain the native queue.
            Stopwatch timeout = Stopwatch.StartNew();
            while (ProfileConnected() == 1 && timeout.ElapsedMilliseconds < 10000)
                Thread.Sleep(25);
            if (ProfileConnected() == 1)
                throw new TimeoutException("Tracy did not finish within 10 seconds of startup.");
        }

        private static void Construct(Assembly assembly, string name)
        {
            Stage(name + " constructor");
            Activator.CreateInstance(assembly.GetType(name, true));
            ManagedTaskBridge.CheckFailures();
            ResourceBridge.CheckFailures();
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
            ResourceBridge.CheckFailures();
        }

        private static void Stage(string name)
        {
            Console.Out.WriteLine("BOOT_STAGE\t" + name);
            Console.Out.Flush();
        }
    }
}
