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
    public static partial class BootTrace
    {
        private const int StackLimit = 2048;
        private const int InitialTickDispatchLimit = 64;
        private const int StartupTicks = 8;
        private const byte StartupComplete = 1;
        private const byte EnterNotInWorld = 2;
        private const byte StartupYield = 4;
        private static readonly ReadSavedObjects savedObjectReader = ReadObjects;
        private static readonly WriteSavedObjects savedObjectWriter = WriteObjects;
        private static readonly ReleaseSavedObjectReader releaseSavedObjectReader = ReleaseSavedObjects;
        private static readonly LookupSavedProxy savedProxyLookup = FindSavedProxy;
        private static readonly LookupSavedQuery savedQueryLookup = FindSavedQuery;
        private static readonly LookupSavedQueryCount savedQueryCountLookup = CountSavedQuery;
        private static readonly SlotPlacementLookup slotPlacementLookup = CheckSlotPlacement;
        private static Func<ulong, ulong, uint, uint> handToolPlacement;
        private static readonly CreateObjectProxy createObjectProxy = CreateSavedObjectProxy;
        private static readonly RemoveObjectProxy removeObjectProxy = RemoveSavedObjectProxy;
        private static readonly UTF8Encoding objectClassEncoding = new UTF8Encoding(false, true);
        private static MethodInfo beginLoadObjects;
        private static MethodInfo endLoadObjects;
        private static Exception savedObjectReadFailure;
        private static SavedProxyScope postLoadProxyScope;
        private static int readingSavedWorld;
        private const int SavedWorldPrepared = 3;

        private sealed class SavedProxyScope
        {
            internal readonly Dictionary<ulong, object> Proxies;
            internal readonly HashSet<ulong> RemovedSaved = new HashSet<ulong>();
            internal readonly PropertyInfo Target;
            internal readonly Dictionary<ulong, CreatedProxy> Created = new Dictionary<ulong, CreatedProxy>();
            internal readonly List<ulong> CreatedOrder = new List<ulong>();
            internal readonly Dictionary<ulong, Thread> Workers = new Dictionary<ulong, Thread>();
            internal readonly Queue<KeyValuePair<ulong, IDisposable>> RetiringWorkers =
                new Queue<KeyValuePair<ulong, IDisposable>>();
            internal bool DrainingRetirements;
            internal WorldReadyBarrier Readiness;
            internal readonly SavedWorldActivation Activation = new SavedWorldActivation();
            internal object Household;
            internal uint Reader;
            internal bool Prepared;
            internal Dictionary<ulong, object> Promoted;
            // PendingAdds inserts these into the simulator's object table in this order.
            internal readonly List<ulong> Published = new List<ulong>();
            internal Exception LookupFailure;
            internal bool InitializingSavedObjects;
            internal int QueriesWaitingForSavedPostLoad;
            internal int QueriesWaitingForCreatedProxy;
            internal int QueriesWaitingForPlacement;
            internal string FirstSavedPostLoadQuery;
            // A world without a save. It has no stacks to continue, and its clock stands until it is entered.
            internal bool NewGame;
            internal string Origin { get { return NewGame ? "the new game" : "the loaded save"; } }
            // The class of every script that is created in its turn.
            internal Dictionary<ulong, string> NewScripts;
            // The lot of the first frames while the played household has none, or none is played.
            internal ulong StartLot;
            // Objects whose new script did not start, by class.
            internal readonly SortedDictionary<string, int> FailedScripts = new SortedDictionary<string, int>(StringComparer.Ordinal);

            // Whether the played household lives on a lot. The game plays, and saves, without one too.
            internal bool HasHome { get { return Household != null && (ulong)ReadField(Household, "mLotId") != 0; } }

            internal SavedProxyScope(Dictionary<ulong, object> proxies, PropertyInfo target)
            {
                Proxies = proxies;
                Target = target;
            }
        }

        private sealed class CreatedProxy
        {
            internal readonly object Proxy;
            internal bool Ready;
            internal bool RegisterOnLoad;

            internal CreatedProxy(object proxy)
            {
                Proxy = proxy;
            }
        }

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ReadSavedObjects(uint streamHandle, uint nativeReaderHandle, int householdRecord,
            ulong householdId, ulong lotId, IntPtr memberIds, int memberCount,
            IntPtr scriptBindings, int bindingCount, ulong globalGroup, IntPtr savedLots, int savedLotCount,
            int deferredCatalogChanges, IntPtr newScripts, int newScriptCount);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ReleaseSavedObjectReader(uint nativeReaderHandle);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int WriteSavedObjects(uint reader, uint writer, uint stream, IntPtr links, int count,
            IntPtr household);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_object_writer", ExactSpelling = true)]
        private static extern int EnableSavedObjectWriter(IntPtr write);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr LookupSavedProxy(ulong guid, int preInit);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr LookupSavedQuery(IntPtr typeToken, IntPtr ids, int count, int confirmedCount,
            out int status);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate uint LookupSavedQueryCount(IntPtr typeToken, IntPtr ids, int count, int confirmedCount,
            out int status);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int SlotPlacementLookup(ulong child, ulong owner, uint name, out uint result);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int CreateObjectProxy(ulong guid, IntPtr classBytes, UIntPtr classLength);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int RemoveObjectProxy(ulong guid);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_boot_take_events", ExactSpelling = true)]
        private static extern byte TakeNativeEvents();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_load_status", ExactSpelling = true)]
        private static extern int WorldLoadStatus();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_load_forget_v1", ExactSpelling = true)]
        private static extern void ForgetWorldLoad();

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

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_object_reader_v2", ExactSpelling = true)]
        private static extern int EnableSavedObjectReader(IntPtr read, IntPtr release);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_proxy_lookup", ExactSpelling = true)]
        private static extern int EnableSavedProxyLookup(IntPtr callback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_query_lookup", ExactSpelling = true)]
        private static extern int EnableSavedQueryLookup(IntPtr callback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_query_count_lookup", ExactSpelling = true)]
        private static extern int EnableSavedQueryCountLookup(IntPtr callback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_slot_placement", ExactSpelling = true)]
        private static extern int EnableSlotPlacement(IntPtr callback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_object_create_enable", ExactSpelling = true)]
        private static extern int EnableObjectFactory(IntPtr create, IntPtr remove);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_object_create", ExactSpelling = true)]
        private static extern ulong CreateObject(ulong instance, uint group, uint type, IntPtr bytes, UIntPtr length);

        /// <summary>Forwards the original creation arguments with the live managed buffer length.</summary>
        public static ulong CreateNativeObject(ulong instance, uint group, uint type, byte[] overrides)
        {
            if (overrides == null || overrides.Length == 0)
                return CreateObject(instance, group, type, IntPtr.Zero, UIntPtr.Zero);
            GCHandle pinned = GCHandle.Alloc(overrides, GCHandleType.Pinned);
            try
            {
                return CreateObject(instance, group, type, pinned.AddrOfPinnedObject(), (UIntPtr)(uint)overrides.Length);
            }
            finally { pinned.Free(); }
        }

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_set_human_spatial", ExactSpelling = true)]
        private static extern int SetSavedHumanSpatial(ulong guid);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_set_little_dog_spatial", ExactSpelling = true)]
        private static extern int SetSavedLittleDogSpatial(ulong guid, uint rawFlags);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_can_post_load", ExactSpelling = true)]
        private static extern int CanPostLoad(uint nativeReaderHandle);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_begin_initialization", ExactSpelling = true)]
        private static extern int BeginSavedInitialization(uint nativeReaderHandle);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_begin_pending_adds", ExactSpelling = true)]
        private static extern int BeginSavedPendingAdds(uint nativeReaderHandle);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_set_publication_order", ExactSpelling = true)]
        private static extern int SetSavedPublicationOrder(uint nativeReaderHandle, ulong[] guids, int count);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_completion_payload", ExactSpelling = true)]
        private static extern long SaveCompletionPayload(uint nativeReaderHandle);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_saved_has_frame_producer", ExactSpelling = true)]
        private static extern int HasSavedFrameProducer();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_stop_thumbnails", ExactSpelling = true)]
        private static extern void StopThumbnails();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_thumbnail_pregeneration_step", ExactSpelling = true)]
        private static extern int ThumbnailPregenerationStep();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "ThumbnailManager_GetPregenerationStatus", ExactSpelling = true)]
        private static extern ulong ThumbnailPregenerationStatus();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_update_sacs", ExactSpelling = true)]
        private static extern ulong UpdateSavedSacs();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_has_pending_sacs", ExactSpelling = true)]
        private static extern int HasPendingSavedSacs();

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
                bool profile = UsesTracy() && !SavedProfileRequested() && !LiveWindowRequested();
                if (!profile)
                    return StartAndGenerateThumbnails();

                WaitForProfile();
                ProfileWorkload(1);
                byte[] report;
                try
                {
                    report = StartAndGenerateThumbnails();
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

        private static SavedProfileFrameDriver liveDriver;

        /// <summary>Verifies the live save and returns the profiling target in game ticks.</summary>
        public static long PrepareSavedProfile()
        {
            try
            {
                var target = SavedProfileWorkload.Prepare();
                if (UsesTracy())
                    WaitForProfile();
                return target;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine(error.GetBaseException());
                throw;
            }
        }

        /// <summary>Opens one trace interval on the same Mono driver thread for both presentation modes.</summary>
        public static void BeginSavedFrames()
        {
            if (UsesTracy())
                ProfileWorkload(1);
        }

        /// <summary>
        /// Moves the scripts' camera to the played Sim and keeps it there, with the call that
        /// the game makes for a click on a portrait. It runs in the next pass of the scheduler.
        /// </summary>
        public static void ShowPlayedSim()
        {
            SavedProfileWorkload.ShowPlayedSim(Assembly.Load("SimIFace"));
        }

        /// <summary>Reads the speed the game runs at, for a window that keeps a requested one.</summary>
        public static long CurrentGameSpeed()
        {
            return SavedProfileWorkload.CurrentGameSpeed();
        }

        /// <summary>
        /// Reads what keeps the game from being played, for a script that waits for it:
        /// 1 is a loading screen, 2 a missing active household, 0 nothing.
        /// </summary>
        public static long PlayObstacle()
        {
            return SavedProfileWorkload.PlayObstacle();
        }

        /// <summary>
        /// Asks the game's season scripts for one season or one weather with the next frame.
        /// The other number is zero.
        /// </summary>
        public static void RequestLiveWeather(int season, int weather)
        {
            SavedProfileWorkload.RequestWeather(Assembly.Load("SimIFace"), season, weather, Stage);
        }

        /// <summary>
        /// Asks the game for one death after the given game minutes: a meteor at the
        /// selected Sim, or its own Sim.Kill for a household Sim that can be killed.
        /// </summary>
        public static void RequestLiveDeath(int minutes, bool direct)
        {
            SavedProfileWorkload.RequestDeath(Assembly.Load("SimIFace"), endLoadObjects.DeclaringType.Assembly,
                minutes, direct, Stage);
        }

        /// <summary>
        /// Keeps the scripts' camera on one Sim: by ID, by its name in UTF-8, or the
        /// selected Sim for zero and an empty name.
        /// </summary>
        public static void RequestLiveFollow(long id, byte[] name)
        {
            SavedProfileWorkload.RequestFollow(Assembly.Load("SimIFace"), unchecked((ulong)id),
                name.Length == 0 ? null : System.Text.Encoding.UTF8.GetString(name));
        }

        /// <summary>Runs the game's Save command once after the given game minutes.</summary>
        public static void RequestLiveSave(int minutes)
        {
            SavedProfileWorkload.RequestSave(Assembly.Load("SimIFace"), minutes, Stage);
        }

        /// <summary>
        /// Starts events of the game by name, each through the game's own entry point:
        /// name[:argument][@minute] in UTF-8, separated by commas.
        /// </summary>
        public static void RequestLiveEvents(byte[] requests)
        {
            SavedProfileWorkload.RequestEvents(System.Text.Encoding.UTF8.GetString(requests), Stage);
        }

        /// <summary>Runs one frame for the live window. A speed of -1 keeps the current setting.</summary>
        public static long AdvanceSavedFrame(int speed)
        {
            try { return SavedProfileWorkload.Advance(speed); }
            catch (Exception error)
            {
                Console.Error.WriteLine(error.GetBaseException());
                throw;
            }
        }

        /// <summary>Returns 1 once the game has left the live scene and the window should close.</summary>
        public static long LiveSessionEnded()
        {
            return SavedProfileWorkload.Ended ? 1 : 0;
        }

        /// <summary>Returns 1 when the game that left the live scene goes to its main menu.</summary>
        public static long LiveSessionLeavesForMenu()
        {
            return SavedProfileWorkload.LeavesForMenu ? 1 : 0;
        }

        private static LiveClock menuClock;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_ui_menu_frame_v1", ExactSpelling = true)]
        private static extern void MenuInterfaceFrame();

        /// <summary>
        /// Runs one frame of a session without a world, which shows the game's main menu.
        /// Returns 1 once its scripts want an installed world, 2 for a saved game, else 0.
        /// </summary>
        public static long AdvanceMenuFrame()
        {
            if (menuClock == null)
            {
                menuClock = new LiveClock();
                ManagedTaskBridge.KeepPlaying(true);
            }
            menuClock.Dispatch();
            ManagedTaskBridge.VerifySimClock();
            ManagedTaskBridge.CheckFailures();
            ResourceBridge.CheckFailures();
            DeliverStartupEvents(TakeNativeEvents());
            MenuInterfaceFrame();
            int world = WorldLoadStatus();
            if (world >= 0)
                return world;
            RequestedWorldFailed();
            return 0;
        }

        /// <summary>
        /// Tells the scripts of the main menu that the world they asked for did not open.
        /// They show their own message and go back to the menu.
        /// </summary>
        public static void RequestedWorldFailed()
        {
            ForgetWorldLoad();
            Stage("the requested world did not open, the game returns to its menu");
            NotifyWorldFailed(Assembly.Load("SimIFace").GetType("Sims3.SimIFace.World", true));
        }

        private static void NotifyWorldFailed(Type world)
        {
            MethodInfo handler = SavedWorldNotification(world, "OnWorldLoadFailed", Type.EmptyTypes);
            WorldEventBridge.Notify(8, () => handler.Invoke(null, null));
        }

        /// <summary>
        /// Tells the game that the player closes its window. Its scripts ask about the unsaved
        /// progress and leave the world, or they stay in it.
        /// </summary>
        public static void AskToQuit()
        {
            NotifyQuit(Assembly.Load("SimIFace").GetType("Sims3.SimIFace.World", true));
        }

        private static void NotifyQuit(Type world)
        {
            MethodInfo handler = SavedWorldNotification(world, "OnQuitApp", Type.EmptyTypes);
            WorldEventBridge.Notify(4, () => handler.Invoke(null, null));
        }

        /// <summary>Measures ordinary live frames and returns the observed game tick delta.</summary>
        public static long RunSavedProfile()
        {
            try { return SavedProfileWorkload.Run(); }
            catch (Exception error)
            {
                Console.Error.WriteLine(error.GetBaseException());
                throw;
            }
        }

        /// <summary>Counts the completed live frames, excluding startup and detail renders.</summary>
        public static long SavedFrameCount()
        {
            return liveDriver.Frames;
        }

        /// <summary>Stops the driver and reports the number of live scheduler dispatches.</summary>
        public static long FinishSavedProfile()
        {
            try { SavedProfileWorkload.Finish(); }
            finally { StopThumbnails(); }
            long dispatches = liveDriver.Dispatches;
            liveDriver = null;
            FinishSavedTrace();
            return dispatches;
        }

        /// <summary>
        /// Lists the script errors of the session as UTF-8: the first in full, then the totals.
        /// Empty when no script failed.
        /// </summary>
        public static byte[] ScriptFailureReport()
        {
            return Encoding.UTF8.GetBytes(ScriptFailures.Report());
        }

        private static void FinishSavedTrace()
        {
            if (UsesTracy())
            {
                ProfileWorkload(0);
                if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("OPENHOOD_BOOT_TRACY_READY")))
                    FinishProfile();
                else
                {
                    // The isolated process owns detached Mono workers, so manual profiler
                    // shutdown is unsafe. Let the Tracy socket worker send the final zone.
                    // The parent verifies the completed window and all frame counts.
                    Thread.Sleep(500);
                    if (ProfileConnected() != 1)
                        throw new InvalidOperationException("Tracy disconnected before the live workload finished.");
                }
            }
        }

        private static bool SavedProfileRequested()
        {
            return !string.IsNullOrEmpty(Environment.GetEnvironmentVariable("OPENHOOD_BOOT_SAVED_PROFILE"));
        }

        // Diagnostic only: keep a live session going past unsupported calls and log each new one.
        // Everything after the first such call rests on a refused answer, so it proves nothing.
        private static bool liveContinueAnnounced;

        /// Ends the session on a refused call, unless a scouting run keeps going.
        private static void ContinueOrStop(string message)
        {
            if (!LiveContinueRequested())
                throw new InvalidOperationException(message);
            if (liveContinueAnnounced)
                return;
            liveContinueAnnounced = true;
            Console.Error.WriteLine("LIVE_CONTINUE the session keeps going past unsupported calls");
        }

        /// Names the step a refusal belongs to. Only a scouting run keeps such a record.
        private static void ScoutStep(string step)
        {
            if (LiveContinueRequested())
                LiveScoutStep(step);
        }

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_live_scout_step",
            CharSet = CharSet.Unicode, ExactSpelling = true)]
        private static extern void LiveScoutStep(string step);

        private static void RequireSupportedCalls(uint nativeReaderHandle, string message)
        {
            if (CanPostLoad(nativeReaderHandle) == 1)
                return;
            ContinueOrStop(message);
        }

        private static bool LiveContinueRequested()
        {
            // A measurement or a check without a window stays strict even when the variable is left set.
            // A new game without a window is a scouting test, which sets the variable itself.
            return (LiveWindowRequested() || NewGameRequested()) && !SavedProfileRequested() && LiveContinue() == 1;
        }

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_live_continue", ExactSpelling = true)]
        private static extern int LiveContinue();

        private static bool LiveWindowRequested()
        {
            return Environment.GetEnvironmentVariable("OPENHOOD_BOOT_LIVE") == "1";
        }

        private static bool UsesTracy()
        {
            return Environment.GetEnvironmentVariable("OPENHOOD_BOOT_PROFILE") == "1";
        }

        private static bool ThumbnailGenerationRequested()
        {
            return Environment.GetEnvironmentVariable("OPENHOOD_BOOT_GENERATE_THUMBNAILS") != null;
        }

        private static byte[] StartAndGenerateThumbnails()
        {
            byte[] result = RunStartup();
            if (result.Length != 0 || !ThumbnailGenerationRequested())
                return result;

            Stage("generate selected catalog thumbnails");
            int timeout = ManagedTaskBridge.StartupTimeoutMillis();
            while (true)
            {
                int next = ThumbnailPregenerationStep();
                if (next < 0)
                    throw new InvalidOperationException("Unable to prepare the thumbnail catalog.");
                if (next == 0)
                    break;
                if (next == 2)
                {
                    ManagedTaskBridge.AdvanceAtMost(ManagedTaskBridge.Now(), InitialTickDispatchLimit, timeout);
                    ManagedTaskBridge.CheckFailures();
                    ResourceBridge.CheckFailures();
                }
            }
            ulong status = ThumbnailPregenerationStatus();
            const ulong mask = (1UL << 20) - 1;
            Stage("processed " + (status & mask) + " thumbnail requests, generated "
                + ((status >> 40) & mask) + " of " + ((status >> 20) & mask) + " sizes");
            return result;
        }

        private static byte[] RunStartup()
        {
            Stage("mount installed resources for managed lookups");
            DelegateLeaseBridge.Enable();
            ResourceBridge.Enable();
            SerializerBridge.Enable();
            WorldEventBridge.Enable();
            Stage("bind script window events");
            UiEventBridge.Enable();
            SacsEventBridge.Enable();
            Stage("bind animation completion");
            AnimationPlaybackBridge.Enable();
            CasModelBridge.Enable();
            PhotoBridge.Enable();
            Stage("bind camera follow events");
            CameraFollowBridge.Enable();
            Stage("bind sound finished callbacks");
            AudioCallbackBridge.Enable();
            Stage("bind sound event modifiers");
            AudioModifierBridge.Enable();
            Stage("bind managed task registration");
            ManagedTaskBridge.EnableLegacyRegistration();

            Assembly scriptCore = Assembly.Load("ScriptCore");
            Construct(scriptCore, "ScriptCore.Simulator");
            PublishEventQueueFactory(scriptCore);
            PublishRandomGenerator(scriptCore);
            Construct(scriptCore, "ScriptCore.DataFactory");
            // Startup tasks can create a FastStreamWriter before a save is selected.
            // The stream provider must outlive those writers, including their finalizers.
            Construct(scriptCore, "ScriptCore.StreamHost");
            Construct(scriptCore, "ScriptCore.LocalizedStringService");
            Construct(scriptCore, "ScriptCore.EAText");
            Construct(scriptCore, "ScriptCore.EATrace");
            Construct(scriptCore, "ScriptCore.NameGuidMapService");
            // SimIFace caches the provider on first access. New Sim descriptions
            // need it for ID allocation, including those created by pet genetics.
            Construct(scriptCore, "ScriptCore.DownloadContent");
            Construct(scriptCore, "ScriptCore.GameUtils");
            Construct(scriptCore, "ScriptCore.CameraController");
            Construct(scriptCore, "ScriptCore.LoadSaveManager");
            if (!SavedTaskResume.Enabled && ThumbnailGenerationRequested())
                Construct(scriptCore, "ScriptCore.ThumbnailManager");
            if (SavedTaskResume.Enabled)
            {
                Construct(scriptCore, "ScriptCore.CacheManager");
                // SimIFace captures this provider on first access. Changes to
                // household membership invalidate its portrait during startup.
                Construct(scriptCore, "ScriptCore.ThumbnailManager");
                Construct(scriptCore, "ScriptCore.LookAtMgr");
            }
            if (SavedTaskResume.Enabled)
                Construct(scriptCore, "ScriptCore.SACS");
            Construct(scriptCore, "ScriptCore.OnlineFeatures");
            Construct(scriptCore, "ScriptCore.SocialFeatures");
            Construct(scriptCore, "ScriptCore.UIManager");
            Construct(scriptCore, "ScriptCore.World");
            Construct(scriptCore, "ScriptCore.CASUtils");
            Construct(scriptCore, "ScriptCore.DeviceConfig");
            Construct(scriptCore, "ScriptCore.Audio");
            Construct(scriptCore, "ScriptCore.AutomationUtils");
            Construct(scriptCore, "ScriptCore.DebugDraw");
            Construct(scriptCore, "ScriptCore.VideoRecorder");
            VideoSettingsMarshaler.EnableNotifications(scriptCore);
            // The seasons scripts restore the saved weather while the world starts.
            // Without this service their task ends on its first call.
            Construct(scriptCore, "ScriptCore.WeatherControl");
            // Cheats and debug commands register here while the gameplay starts.
            Construct(scriptCore, "ScriptCore.CommandSystem");
            Construct(scriptCore, "ScriptCore.UserToolUtils");
            Construct(scriptCore, "ScriptCore.CTProductModularObject");
            Construct(scriptCore, "ScriptCore.ProfilerUtils");
            Construct(scriptCore, "ScriptCore.Slots");
            Construct(scriptCore, "ScriptCore.Animation");
            if (SavedTaskResume.Enabled)
            {
                Stage("ScriptCore.RouteManager providers");
                RuntimeHelpers.RunClassConstructor(
                    scriptCore.GetType("ScriptCore.RouteManager", true).TypeHandle);
            }
            Stage("ScriptCore.StopWatch factory");
            RuntimeHelpers.RunClassConstructor(
                scriptCore.GetType("ScriptCore.StopWatch", true).TypeHandle);
            Stage("ScriptCore.Swarm visual effect factory");
            RuntimeHelpers.RunClassConstructor(
                scriptCore.GetType("ScriptCore.Swarm", true).TypeHandle);
            Assembly gameplay = Assembly.Load("Sims3GameplaySystems");
            if (SavedTaskResume.Enabled)
            {
                Construct(scriptCore, "ScriptCore.Objects");
                Construct(scriptCore, "ScriptCore.Queries");
            }
            Assembly simInterface = Assembly.Load("SimIFace");
            ScriptServices.Report(simInterface, SavedTaskResume.Enabled, Console.Out);
            Construct(gameplay, "Sims3.Gameplay.Gameflow");

            Invoke(simInterface, "Sims3.SimIFace.Simulator", "OnPostInit");
            string selectedSave = Environment.GetEnvironmentVariable("OPENHOOD_BOOT_SAVE");
            Stage("bind the managed simulation clock to scheduler ticks");
            ManagedTaskBridge.EnableSimClock(gameplay.GetType("Sims3.Gameplay.Utilities.SimClock", true),
                scriptCore.GetType("ScriptCore.Simulator", true));
            int startupTimeout = ManagedTaskBridge.StartupTimeoutMillis();
            var clock = Stopwatch.StartNew();
            for (long tick = 0; tick < StartupTicks; )
            {
                long remaining = startupTimeout - clock.ElapsedMilliseconds;
                if (remaining <= 0)
                    throw new TimeoutException("Startup did not finish within " + startupTimeout + " ms at tick " + tick + ".");
                Stage("dispatch startup tasks at game tick " + tick);
                int dispatched = ManagedTaskBridge.AdvanceAtMost(tick, InitialTickDispatchLimit, (int)remaining);
                ManagedTaskBridge.VerifySimClock();
                ResourceBridge.CheckFailures();
                int worldStatus = WorldLoadStatus();
                if (worldStatus == 1)
                {
                    Stage("queued an installed world through original world transition");
                    return CheckNewGame(scriptCore);
                }
                if (worldStatus == 2)
                {
                    Stage("queued selected save through original world transition");
                    return CheckSelectedSave(scriptCore, selectedSave);
                }
                if (worldStatus < 0)
                    throw new InvalidOperationException("Unable to open the requested world package.");
                if (dispatched == InitialTickDispatchLimit)
                {
                    return Encoding.UTF8.GetBytes(
                        "Startup dispatch limit reached at game tick " + tick + " ("
                        + InitialTickDispatchLimit + " worker permits). See the native trace.");
                }
                byte events = TakeNativeEvents();
                DeliverStartupEvents(events);
                tick = NextStartupTick(tick, events);
            }

            if (!string.IsNullOrEmpty(selectedSave)
                || !string.IsNullOrEmpty(Environment.GetEnvironmentVariable("OPENHOOD_BOOT_WORLD")))
            {
                return Encoding.UTF8.GetBytes(
                    "The selected world was not requested within the startup trace horizon.");
            }
            return new byte[0];
        }

        private static bool startupSent;

        // The events of a program that has no world: at its start and in its main menu.
        private static void DeliverStartupEvents(byte events)
        {
            if ((events & (StartupComplete | EnterNotInWorld)) == 0)
                return;
            Assembly simInterface = Assembly.Load("SimIFace");
            if ((events & StartupComplete) != 0 && !startupSent)
            {
                WorldEventBridge.Notify(0, () => Invoke(simInterface, "Sims3.SimIFace.World", "OnStartupApp"));
                startupSent = true;
            }
            if ((events & EnterNotInWorld) != 0)
                WorldEventBridge.Notify(1, () => Invoke(simInterface, "Sims3.SimIFace.World", "OnEnterNotInWorld"));
        }

        // A loader can yield once per group of initializers. The next permit
        // resumes that work without consuming another simulation tick.
        private static long NextStartupTick(long tick, byte events)
        {
            return events == StartupYield ? tick : tick + 1;
        }

        /// Binds the callbacks through which native code reads the objects of a world.
        private static void EnableWorldObjects(Assembly scriptCore)
        {
            Type manager = scriptCore.GetType("ScriptCore.LoadSaveManager", true);
            beginLoadObjects = manager.GetMethod("BeginLoadObjects",
                BindingFlags.Static | BindingFlags.NonPublic, null,
                new[] { typeof(uint), typeof(uint) }, null);
            if (beginLoadObjects == null || beginLoadObjects.ReturnType != typeof(void))
                throw new MissingMethodException(manager.FullName, "BeginLoadObjects(uint, uint)");
            endLoadObjects = manager.GetMethod("EndLoadObjects",
                BindingFlags.Static | BindingFlags.NonPublic, null, Type.EmptyTypes, null);
            if (endLoadObjects == null || endLoadObjects.ReturnType != typeof(void))
                throw new MissingMethodException(manager.FullName, "EndLoadObjects()");
            if (EnableSavedProxyLookup(Marshal.GetFunctionPointerForDelegate(savedProxyLookup)) != 1)
                throw new InvalidOperationException("Unable to initialize the saved proxy lookup.");
            if (EnableSavedQueryLookup(Marshal.GetFunctionPointerForDelegate(savedQueryLookup)) != 1)
                throw new InvalidOperationException("Unable to initialize the saved query lookup.");
            if (EnableSavedQueryCountLookup(Marshal.GetFunctionPointerForDelegate(savedQueryCountLookup)) != 1)
                throw new InvalidOperationException("Unable to initialize the saved query count lookup.");
            var worldType = Assembly.Load("SimIFace").GetType("Sims3.SimIFace.World", true);
            var placement = worldType.GetMethod("HandToolAllowPlacementInSlot",
                BindingFlags.NonPublic | BindingFlags.Static | BindingFlags.DeclaredOnly | BindingFlags.ExactBinding,
                null, new[] { typeof(ulong), typeof(ulong), typeof(uint) }, null);
            if (placement == null || placement.ReturnType != typeof(uint))
                throw new MissingMethodException(worldType.FullName, "HandToolAllowPlacementInSlot");
            handToolPlacement = (Func<ulong, ulong, uint, uint>)Delegate.CreateDelegate(
                typeof(Func<ulong, ulong, uint, uint>), placement);
            if (EnableSlotPlacement(Marshal.GetFunctionPointerForDelegate(slotPlacementLookup)) != 1)
                throw new InvalidOperationException("Unable to initialize the slot placement callback.");
            RouteLockBridge.EnableCallbacks();
            if (EnableObjectFactory(Marshal.GetFunctionPointerForDelegate(createObjectProxy),
                Marshal.GetFunctionPointerForDelegate(removeObjectProxy)) != 1)
                throw new InvalidOperationException("Unable to initialize the object factory.");
            if (EnableSavedObjectReader(Marshal.GetFunctionPointerForDelegate(savedObjectReader),
                Marshal.GetFunctionPointerForDelegate(releaseSavedObjectReader)) != 1)
                throw new InvalidOperationException("Unable to initialize the saved object reader.");
            if (EnableSavedObjectWriter(Marshal.GetFunctionPointerForDelegate(savedObjectWriter)) != 1)
                throw new InvalidOperationException("Unable to initialize the object graph writer.");
        }

        // The host names the save on the command line of the game, which forces
        // the live mode. The menu does not: without a selected Sim it opens the town.
        private static void StartLikeTheMenu(Type gameStates)
        {
            gameStates.GetProperty("ForceStateChange", BindingFlags.Public | BindingFlags.Static).SetValue(null, false, null);
        }

        private static byte[] CheckSelectedSave(Assembly scriptCore, string selectedSave)
        {
            EnableWorldObjects(scriptCore);
            Stage("open selected save through LoadSaveManager");
            uint handle = CreateLoadSaveFileInfo(selectedSave);
            if (handle == 0)
                return Encoding.UTF8.GetBytes("LoadSaveManager could not open the selected save.");

            try
            {
                if (LoadGame(handle))
                {
                    RegisterLiveSavedProfile();
                    return new byte[0];
                }
                if (savedObjectReadFailure != null)
                    throw new InvalidOperationException("The managed saved object reader stopped.", savedObjectReadFailure);
                if (HasPreparedSave())
                {
                    var scope = Volatile.Read(ref postLoadProxyScope);
                    // The scripts can wait for a frame before the world is entered.
                    if (!scope.HasHome)
                    {
                        scope.StartLot = StartLot();
                        StartLikeTheMenu(Assembly.Load("Sims3GameplaySystems").GetType("Sims3.Gameplay.GameStates", true));
                    }
                    if (TryActivatePreparedSave(scope))
                    {
                        RegisterLiveSavedProfile();
                        return new byte[0];
                    }
                    return Encoding.UTF8.GetBytes("The saved world is prepared and awaits native save completion and scene readiness.");
                }
                return Encoding.UTF8.GetBytes("LoadGame did not finish save activation.");
            }
            finally
            {
                if (!ReleaseLoadSaveFileInfo(handle))
                    throw new InvalidOperationException("LoadSaveManager could not release the selected save.");
            }
        }

        private static void RegisterLiveSavedProfile()
        {
            bool profile = SavedProfileRequested();
            if (!profile && !LiveWindowRequested())
                return;
            var scope = Volatile.Read(ref postLoadProxyScope);
            if (scope == null || Volatile.Read(ref scope.Prepared))
                throw new InvalidOperationException("The selected save is not active.");
            var gameplay = Assembly.Load("Sims3GameplaySystems");
            var lotId = SavedHouseholdLot();
            if (lotId == 0)
                throw new InvalidOperationException("The world has no lot to show.");
            // Only play goes on after a refusal. Loading has ended here.
            bool played = !profile && LiveRefusals.Start();
            liveDriver = SavedProfileWorkload.RegisterLive(gameplay, Assembly.Load("SimIFace"),
                scope.HasHome ? scope.Household : null, lotId, () => ReferenceEquals(Volatile.Read(ref postLoadProxyScope), scope)
                    && !Volatile.Read(ref scope.Prepared),
                () =>
                {
                    CheckSavedLookupFailure(scope);
                    if (CanPostLoad(scope.Reader) == 1)
                        return;
                    if (played)
                        LiveRefusals.Observe(gameplay);
                    else
                        ContinueOrStop("The live saved world requested an unsupported native operation.");
                }, profile);
        }

        private static void VerifySavedWorldNotifications(Type world)
        {
            SavedWorldNotification(world, "OnFinishedLoadingSaveGame", new[] { typeof(uint) });
            SavedWorldNotification(world, "OnWorldLoadFinished", Type.EmptyTypes);
        }

        private static MethodInfo SavedWorldNotification(Type world, string name, Type[] arguments)
        {
            const BindingFlags flags = BindingFlags.Static | BindingFlags.NonPublic
                | BindingFlags.DeclaredOnly | BindingFlags.ExactBinding;
            var method = world.GetMethod(name, flags, null, arguments, null);
            if (method == null || !method.IsPrivate || method.ContainsGenericParameters || method.ReturnType != typeof(void))
                throw new InvalidOperationException("The original World." + name + " handler is unavailable.");
            return method;
        }

        // The original records what a script's handler of a load event throws and loads
        // on. Any other error means that the handler never ran, and stops the load.
        private static void NotifySavedWorld(Type world, uint id, params object[] arguments)
        {
            string name = id == 5 ? "OnWorldLoadStarted" : id == 7 ? "OnWorldLoadFinished"
                : id == 9 ? "OnFinishedLoadingWorldFile" : "OnFinishedLoadingSaveGame";
            MethodInfo handler = SavedWorldNotification(world, name, Type.GetTypeArray(arguments));
            try { WorldEventBridge.Notify(id, () => handler.Invoke(null, arguments), arguments); }
            catch (TargetInvocationException error)
            {
                ManagedTaskBridge.CallbackFailed("world event " + id, 0, error);
            }
        }

        private static bool TryActivatePreparedSave(SavedProxyScope scope)
        {
            Type world = Assembly.Load("SimIFace").GetType("Sims3.SimIFace.World", true);
            VerifySavedWorldNotifications(world);
            Stage("verified original saved-world notification signatures");
            ScoutStep("activation");
            bool producer;
            try { producer = HasSavedFrameProducer() == 1; }
            catch (EntryPointNotFoundException) { return false; }
            if (!producer || scope == null || !ReferenceEquals(Volatile.Read(ref postLoadProxyScope), scope)
                || !Volatile.Read(ref scope.Prepared))
                return false;

            Assembly gameplay = scope.Household == null ? Assembly.Load("Sims3GameplaySystems")
                : scope.Household.GetType().Assembly;
            Type gameStates = gameplay.GetType("Sims3.Gameplay.GameStates", true);
            var householdProperty = gameplay.GetType("Sims3.Gameplay.CAS.Household", true)
                .GetProperty("ActiveHousehold", BindingFlags.Public | BindingFlags.Static);
            if (householdProperty == null || householdProperty.GetGetMethod() == null)
                throw new InvalidOperationException("The original live household state is unavailable.");
            var isLive = StateCheck(gameStates, "IsLiveState");
            // Without a selected Sim the scripts open the town editor in place of the live mode.
            var entered = scope.HasHome ? isLive : EnteredWorld(gameStates);
            if (entered())
                throw new InvalidOperationException("The original live state was entered before saved-world activation.");

            long payload = SaveCompletionPayload(scope.Reader);
            if (!scope.Activation.Notify(scope.Readiness, payload, producer,
                count =>
                {
                    NotifySavedWorld(world, 10, count);
                    CheckSavedActivationCallbacks(scope);
                    Stage("delivered original World.OnFinishedLoadingSaveGame (" + count + ")");
                },
                () =>
                {
                    NotifySavedWorld(world, 7);
                    CheckSavedActivationCallbacks(scope);
                    Stage("delivered original World.OnWorldLoadFinished");
                }))
                return false;

            return DispatchActivation(scope, entered, reached =>
            {
                bool live = reached && scope.Household != null && isLive();
                if (!(live ? scope.Activation.ConfirmLive(true, scope.Household, householdProperty.GetValue(null, null))
                    : scope.Activation.ConfirmWithoutHousehold(reached)))
                    return false;
                Volatile.Write(ref scope.Prepared, false);
                Stage(live ? "entered original InWorld live state with the restored active household"
                    : "entered original InWorld state of a save without a played home");
                ScoutStep("live");
                if (SavedTaskResume.Accepted != 0)
                    Stage("saved task continuations during activation (" + SavedTaskResume.Continued + "/"
                        + SavedTaskResume.Accepted + " entered)");
                return true;
            });
        }

        /// Runs the tasks of a loaded world until its original state is entered and confirmed.
        private static bool DispatchActivation(SavedProxyScope scope, Func<bool> entered, Func<bool, bool> confirm)
        {
            int timeout = ManagedTaskBridge.StartupTimeoutMillis();
            var stopwatch = Stopwatch.StartNew();
            long loadingTick = ManagedTaskBridge.Now();
            while (stopwatch.ElapsedMilliseconds < timeout)
            {
                int remaining = timeout - (int)stopwatch.ElapsedMilliseconds;
                if (remaining <= 0)
                    break;
                int dispatched = ManagedTaskBridge.AdvanceSavedActivation(loadingTick, InitialTickDispatchLimit, remaining, entered);
                ManagedTaskBridge.VerifySimClock();
                CheckSavedActivationCallbacks(scope);
                if (confirm(entered()))
                {
                    Stage(ManagedTaskBridge.PassProfile());
                    return true;
                }
                // Loading waits on frame and scene events. Future simulation ticks
                // are driven after the original live state has started.
                if (dispatched == 0)
                    Thread.Sleep(1);
            }
            return false;
        }

        private static void CheckSavedActivationCallbacks(SavedProxyScope scope)
        {
            CheckSavedLookupFailure(scope);
            ManagedTaskBridge.CheckFailures();
            ResourceBridge.CheckFailures();
            if (CanPostLoad(scope.Reader) != 1)
                ContinueOrStop("Saved world activation requested an unsupported native operation.");
        }

        private static void TraceRestoredCalendar(Assembly gameplay)
        {
            try
            {
                var clock = gameplay.GetType("Sims3.Gameplay.Utilities.SimClock", true);
                const BindingFlags flags = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
                var current = (long)clock.GetProperty("CurrentTicks", flags).GetValue(null, null);
                var start = (long)clock.GetProperty("StartTicks", flags).GetValue(null, null);
                var advanced = (long)clock.GetProperty("TicksAdvanced", flags).GetValue(null, null);
                Stage(string.Format(System.Globalization.CultureInfo.InvariantCulture,
                    "saved calendar current={0} start={1} advanced={2} scheduler={3}",
                    current, start, advanced, ManagedTaskBridge.Now()));
            }
            catch (Exception error)
            {
                Stage("saved calendar snapshot unavailable (" + error.GetType().Name + ")");
            }
        }

        // Every row is a GUID followed by two signed 32-bit ordinals. Groups
        // start a run of objects. The managed writer owns the new OBJS indices.
        private static int WriteObjects(uint reader, uint writer, uint stream, IntPtr links, int count, IntPtr household)
        {
            var scope = Volatile.Read(ref postLoadProxyScope);
            if (reader == 0 || scope == null || scope.Reader != reader || Volatile.Read(ref scope.Prepared)
                || links == IntPtr.Zero || household == IntPtr.Zero || count <= 0 || count > int.MaxValue / 16)
                return 0;
            try
            {
                Type manager = beginLoadObjects.DeclaringType;
                var begin = SaveDelegate<Action<uint>>(manager, "BeginSaveObjects", typeof(uint));
                var group = SaveDelegate<Func<ulong, int>>(manager, "SaveObjectGroup", typeof(ulong));
                var save = SaveDelegate<Func<ulong, int>>(manager, "SaveObject", typeof(ulong));
                var stack = SaveDelegate<Func<ulong, int>>(manager, "SaveObjectStack", typeof(ulong));
                var rows = new SavedObjectRows(group, save, stack, id => AddObjectGroup(manager, id), Stage);
                var end = SaveDelegate<Func<uint, bool>>(manager, "EndSaveObjects", typeof(uint));
                bool complete = false;
                begin(writer);
                try
                {
                    rows.Write(links, count);
                }
                finally
                {
                    complete = end(stream);
                }
                if (!complete || !ReferenceEquals(scope, Volatile.Read(ref postLoadProxyScope)))
                    return 0;
                NamePlayedHousehold(household);
                return 1;
            }
            catch (Exception error)
            {
                Stage("Managed save failed: " + SavedObjectRows.OneLine(error));
                return 0;
            }
        }

        // A handler of the scripts threw between the start of the group and its own
        // record. Without the record none of its objects could be loaded.
        private static int AddObjectGroup(Type manager, ulong id)
        {
            const BindingFlags any = BindingFlags.Static | BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public;
            object groups = manager.GetField("mObjectGroups", any)
                .GetValue(manager.GetField("sInstance", any).GetValue(null));
            var arguments = new object[] { id, null };
            if (!(bool)groups.GetType().GetMethod("TryGetValue").Invoke(groups, arguments))
                return -1;
            object writer = manager.GetField("mObjectGroupWriter", any).GetValue(null);
            return (int)writer.GetType().GetMethod("AddObject", new[] { typeof(object) })
                .Invoke(writer, new[] { arguments[1] });
        }

        // A save goes on with one household, and the loader looks for it in the graph.
        // Two numbers, its ID and that of its lot, stay zero while none is played.
        private static void NamePlayedHousehold(IntPtr ids)
        {
            var type = Assembly.Load("Sims3GameplaySystems").GetType("Sims3.Gameplay.CAS.Household", true);
            object played = type.GetProperty("ActiveHousehold", BindingFlags.Static | BindingFlags.Public)
                .GetValue(null, null);
            if (played == null)
                return;
            string[] names = { "HouseholdId", "LotId" };
            for (int index = 0; index < names.Length; ++index)
                Marshal.WriteInt64(ids, 8 * index, unchecked((long)(ulong)type.GetProperty(names[index]).GetValue(played, null)));
        }

        private static T SaveDelegate<T>(Type type, string method, Type argument) where T : class
        {
            var target = type.GetMethod(method, BindingFlags.Static | BindingFlags.NonPublic
                | BindingFlags.Public | BindingFlags.ExactBinding, null, new[] { argument }, null);
            if (target == null)
                throw new MissingMethodException(type.FullName, method);
            return (T)(object)Delegate.CreateDelegate(typeof(T), target);
        }

        private static int ReadObjects(uint streamHandle, uint nativeReaderHandle, int householdRecord, ulong householdId,
            ulong lotId, IntPtr memberIds, int memberCount, IntPtr scriptBindings, int bindingCount,
            ulong globalGroup, IntPtr savedLots, int savedLotCount, int deferredCatalogChanges,
            IntPtr newScripts, int newScriptCount)
        {
            if (Interlocked.CompareExchange(ref readingSavedWorld, 1, 0) != 0)
                return 0;
            try
            {
                if (Volatile.Read(ref postLoadProxyScope) != null)
                    return 0;
                savedObjectReadFailure = null;
                var readiness = new WorldReadyBarrier();
                Assembly simInterface = Assembly.Load("SimIFace");
                Assembly gameplay = Assembly.Load("Sims3GameplaySystems");
                if (nativeReaderHandle != 0)
                    BeginWorldLoad(simInterface, gameplay, globalGroup, savedLots, savedLotCount,
                        deferredCatalogChanges, readiness);
                Stage("read saved script objects through LoadSaveManager.BeginLoadObjects");
                beginLoadObjects.Invoke(null, new object[] { streamHandle, nativeReaderHandle });
                if (Environment.GetEnvironmentVariable("OPENHOOD_SCOPED_SAVED_TASK_PROBE") == "1")
                    TraceRestoredCalendar(gameplay);
                MethodInfo item;
                int count;
                object reader = GetSavedObjectReader(out item, out count);
                // The town editor can save while no household is played.
                object household = householdId == 0 ? null : VerifyHousehold(reader, item, count, householdRecord,
                    householdId, lotId, memberIds, memberCount);
                object invalidContext;
                Array taskContexts = ReadSavedTaskState(out invalidContext);
                if (nativeReaderHandle != 0)
                {
                    Stage("bind staged script proxies to the saved managed graph");
                    var taskStacks = new Dictionary<int, object>();
                    ulong[] boundOrder;
                    Dictionary<ulong, object> proxies = BindSavedProxies(reader, item, count, scriptBindings,
                        bindingCount, taskStacks, taskContexts, invalidContext, readiness, out boundOrder);
                    Stage("bound staged script proxies (" + proxies.Count + ")");
                    // An object can be saved without its script. The original makes a new one of its class.
                    Dictionary<ulong, string> classes;
                    boundOrder = ReadNewScripts(newScripts, newScriptCount, boundOrder, out classes);
                    foreach (var script in classes)
                    {
                        readiness.AddCreated(script.Key, true);
                        Stage("SAVED_SCRIPT_MISSING object " + script.Key.ToString("X16") + ", the game makes a new "
                            + script.Value);
                    }
                    ulong[] initializationOrder = GetSavedInitializationOrder(boundOrder);
                    if (initializationOrder.Length != 0)
                        Stage("InitObjects order for host binding sequence (" + initializationOrder.Length
                            + "), first GUID " + initializationOrder[0].ToString("X16"));
                    object globalAlarm = GetSavedGlobalAlarm(simInterface, gameplay, globalGroup);
                    bool prepared = RunSavedObjectsPostLoad(proxies, taskStacks, boundOrder, initializationOrder,
                        nativeReaderHandle, globalAlarm, gameplay, household, readiness, classes);
                    return prepared ? SavedWorldPrepared : 2;
                }
                return 1;
            }
            catch (Exception error)
            {
                savedObjectReadFailure = error;
                return 0;
            }
            finally
            {
                Volatile.Write(ref readingSavedWorld, 0);
            }
        }

        /// The events of a world load that come before the first script object, in the order of the original.
        private static void BeginWorldLoad(Assembly simInterface, Assembly gameplay, ulong globalGroup,
            IntPtr lots, int lotCount, int deferredCatalogChanges, WorldReadyBarrier readiness)
        {
            NotifySavedWorld(simInterface.GetType("Sims3.SimIFace.World", true), 5);
            ManagedTaskBridge.CheckFailures();
            ResourceBridge.CheckFailures();
            Stage("delivered original World.OnWorldLoadStarted");
            PrepareSavedLots(simInterface, gameplay, globalGroup, lots, lotCount);
            readiness.Block();
            readiness.ObserveDeferredCatalogChanges(deferredCatalogChanges);
            Invoke(beginLoadObjects.DeclaringType.Assembly, "ScriptCore.LoadSaveManager", "OnObjectGroupsPreLoad");
            NotifySavedLotTypes(simInterface, lots, lotCount);
        }

        private static void PrepareSavedLots(Assembly simInterface, Assembly gameplay, ulong globalGroup,
            IntPtr rows, int count)
        {
            const int lotRowSize = sizeof(ulong) + 2 * sizeof(int);
            const string worldName = "Sims3.SimIFace.World";
            const string lotManagerName = "Sims3.Gameplay.Core.LotManager";
            if (globalGroup == 0 || globalGroup == ulong.MaxValue || count < 0
                || count > int.MaxValue / lotRowSize || (count != 0 && rows == IntPtr.Zero))
                throw new InvalidOperationException("Invalid saved lot table.");

            var lotIds = new HashSet<ulong>();
            var lots = new KeyValuePair<ulong, bool>[count];
            for (int index = 0; index < count; ++index)
            {
                int offset = index * lotRowSize;
                ulong lotId = unchecked((ulong)Marshal.ReadInt64(rows, offset));
                int editable = Marshal.ReadInt32(rows, offset + sizeof(ulong));
                int reserved = Marshal.ReadInt32(rows, offset + sizeof(ulong) + sizeof(int));
                if (lotId == 0 || lotId == ulong.MaxValue || lotId == globalGroup || !lotIds.Add(lotId)
                    || (editable != 0 && editable != 1) || reserved != 0)
                    throw new InvalidOperationException("Invalid saved lot entry.");
                lots[index] = new KeyValuePair<ulong, bool>(lotId, editable == 1);
            }

            Type world = simInterface.GetType(worldName, true);
            Type manager = gameplay.GetType(lotManagerName, true);
            var globalId = world.GetProperty("GlobalObjectManagerId", BindingFlags.Public | BindingFlags.Static);
            var lotAdded = world.GetMethod("OnLotAdded", BindingFlags.NonPublic | BindingFlags.Static,
                null, new[] { typeof(ulong), typeof(bool) }, null);
            var getLot = manager.GetMethod("GetLot", BindingFlags.Public | BindingFlags.Static,
                null, new[] { typeof(ulong) }, null);
            if (globalId == null || lotAdded == null || lotAdded.ReturnType != typeof(void) || getLot == null)
                throw new InvalidOperationException("The saved lot startup contract is unavailable.");

            object id = globalId.GetValue(null, null);
            if (!Equals(ReadField(id, "mValue"), globalGroup))
                throw new InvalidOperationException("The world returned a different saved global object group.");

            // The normal world transition has already registered the world lot and its callbacks.
            VerifyRegisteredLot(getLot, ulong.MaxValue, false);
            foreach (var lot in lots)
            {
                if (NotifySavedLot(13, lotAdded, lot.Key, lot.Value))
                    VerifyRegisteredLot(getLot, lot.Key, lot.Value);
            }
            ManagedTaskBridge.CheckFailures();
            ResourceBridge.CheckFailures();
            Stage("registered saved lots through original callbacks (" + count + " lots and world lot)");
        }

        // The original records what a script's handler of a lot event throws and loads
        // on. An error of this layer still stops the load in CheckFailures.
        private static bool NotifySavedLot(uint id, MethodInfo handler, params object[] arguments)
        {
            try
            {
                WorldEventBridge.Notify(id, () => handler.Invoke(null, arguments), arguments);
                return true;
            }
            catch (Exception error)
            {
                ManagedTaskBridge.CallbackFailed("lot event " + id, (ulong)arguments[0], error);
                return false;
            }
        }

        // Lot.mLotType is not saved. A lot stays residential until this event, which
        // the original sends for every lot when it reads the lot's description. The
        // lot's display levels follow in the same read, its bounds end it. The scripts
        // take a lot's corners from the bounds: without them no reset finds a place.
        private static void NotifySavedLotTypes(Assembly simInterface, IntPtr rows, int count)
        {
            const int lotRowSize = sizeof(ulong) + 2 * sizeof(int);
            const BindingFlags flags = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;
            Type world = simInterface.GetType("Sims3.SimIFace.World", true);
            MethodInfo getType = world.GetMethod("GetLotType", flags, null, new[] { typeof(ulong) }, null);
            MethodInfo changed = world.GetMethod("OnLotTypeChanged", flags, null,
                new[] { typeof(ulong), typeof(int) }, null);
            MethodInfo levels = world.GetMethod("OnLotLevelInfoChange", flags, null, new[] { typeof(ulong) }, null);
            MethodInfo bounds = world.GetMethod("OnLotBoundsChanged", flags, null, new[] { typeof(ulong) }, null);
            if (getType == null || changed == null || levels == null || bounds == null)
                throw new InvalidOperationException("The saved lot type contract is unavailable.");

            var totals = new SortedDictionary<int, int>();
            for (int index = 0; index < count; ++index)
            {
                ulong lot = unchecked((ulong)Marshal.ReadInt64(rows, index * lotRowSize));
                int type = Convert.ToInt32(getType.Invoke(null, new object[] { lot }));
                NotifySavedLot(16, changed, lot, type);
                NotifySavedLot(68, levels, lot);
                NotifySavedLot(15, bounds, lot);
                int total;
                totals.TryGetValue(type, out total);
                totals[type] = total + 1;
            }
            ManagedTaskBridge.CheckFailures();
            ResourceBridge.CheckFailures();
            var report = new List<string>();
            foreach (var pair in totals)
                report.Add("type " + pair.Key + ": " + pair.Value);
            Stage("delivered saved lot types (" + string.Join(", ", report) + ")");
        }

        private static void VerifyRegisteredLot(MethodInfo getLot, ulong lotId, bool editable)
        {
            object lot = getLot.Invoke(null, new object[] { lotId });
            if (lot == null || !Equals(ReadField(lot, "mLotId"), lotId)
                || !Equals(ReadField(lot, "mIsEditable"), editable))
                throw new InvalidOperationException("The original callbacks did not register a saved lot.");
        }

        private static object GetSavedGlobalAlarm(Assembly simInterface, Assembly gameplay, ulong globalGroup)
        {
            Type manager = simInterface.GetType("Sims3.SimIFace.LoadSaveManager", true);
            Type savedLotData = gameplay.GetType("Sims3.Gameplay.Core.Lot+SavedData", true);
            var getGlobalGroup = manager.GetMethod("GetGlobalObjectGroup", Type.EmptyTypes);
            object group = getGlobalGroup == null ? null : getGlobalGroup.Invoke(null, null);
            if (group == null || !Equals(ReadField(group, "mId"), globalGroup))
                throw new InvalidOperationException("The original reader did not restore the saved global object group.");

            var find = group.GetType().GetMethod("FindAttachedObject", new[] { typeof(Type) });
            object data = find == null ? null : find.Invoke(group, new object[] { savedLotData });
            object alarm = ReadField(data, "mAlarmManager");
            if (alarm == null)
                throw new InvalidOperationException("The saved world lot has no alarm manager.");
            Stage("verified saved world alarm in the original global object group");
            return alarm;
        }

        private static Array ReadSavedTaskState(out object invalidContext)
        {
            invalidContext = null;
            var manager = beginLoadObjects.DeclaringType;
            const BindingFlags statics = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
            var taskStateField = manager.GetField("sTaskStates", statics);
            if (taskStateField == null)
                throw new MissingFieldException(manager.FullName, "sTaskStates");
            object tasks = taskStateField.GetValue(null);
            if (tasks == null)
                return null;
            var methods = ReadField(tasks, "mMethodList") as IList;
            var contexts = ReadField(tasks, "mSavedTaskContexts") as Array;
            var invalidField = tasks.GetType().GetField("InvalidSavedTaskContext", statics);
            if (methods == null || contexts == null || invalidField == null)
                throw new InvalidOperationException("The saved task-state tables cannot be inspected.");
            invalidContext = invalidField.GetValue(null);
            if (invalidContext == null)
                throw new InvalidOperationException("The saved task-state rejection sentinel is missing.");
            int validMethods = 0;
            foreach (object method in methods)
            {
                var handle = (RuntimeMethodHandle)ReadField(method, "handle");
                if (handle.Value != IntPtr.Zero)
                    ++validMethods;
            }
            int retained = 0;
            int rejected = 0;
            foreach (object context in contexts)
            {
                if (context == null)
                    continue;
                if (ReferenceEquals(context, invalidContext))
                    ++rejected;
                else
                    ++retained;
            }
            Stage("read saved task contexts (" + validMethods + " validated methods, "
                + retained + " retained contexts, " + rejected + " rejected contexts)");
            return contexts;
        }

        private static bool RunSavedObjectsPostLoad(Dictionary<ulong, object> proxies,
            Dictionary<int, object> taskStacks, ulong[] boundOrder, ulong[] initializationOrder,
            uint nativeReaderHandle, object globalAlarm, Assembly gameplay, object household,
            WorldReadyBarrier readiness, Dictionary<ulong, string> newScripts)
        {
            var proxyType = endLoadObjects.DeclaringType.Assembly.GetType("ScriptCore.ScriptProxy", true);
            var target = proxyType.GetProperty("Target");
            if (target == null || !target.CanRead)
                throw new InvalidOperationException("The original script proxy target is unavailable.");
            var scope = new SavedProxyScope(proxies, target) { Reader = nativeReaderHandle, Readiness = readiness, Household = household,
                NewGame = globalAlarm == null, NewScripts = newScripts };
            if (Interlocked.CompareExchange(ref postLoadProxyScope, scope, null) != null)
                throw new InvalidOperationException("A saved proxy lookup is already in scope.");
            bool retained = false;
            try
            {
                RegisterSavedSpatialTargets(gameplay, scope, SetSavedHumanSpatial, SetSavedLittleDogSpatial);
                VerifySavedProxyLookup(proxies);
                Stage("verified original pre-initialization proxy lookup");
                if (CanPostLoad(nativeReaderHandle) != 1)
                    throw new InvalidOperationException("The staged native world is incomplete for post-load.");
                Stage("finish saved script objects through LoadSaveManager.EndLoadObjects");
                endLoadObjects.Invoke(null, null);
                if (CanPostLoad(nativeReaderHandle) != 1)
                    throw new InvalidOperationException("EndLoadObjects requires unsupported native services.");
                Stage("completed original EndLoadObjects");
                readiness.Unblock();
                Invoke(endLoadObjects.DeclaringType.Assembly, "ScriptCore.LoadSaveManager", "OnObjectGroupsPostLoad");
                if (!scope.NewGame)
                {
                    var alarmGlobal = globalAlarm.GetType().GetProperty("Global", BindingFlags.Public | BindingFlags.Static);
                    if (alarmGlobal == null || !ReferenceEquals(alarmGlobal.GetValue(null, null), globalAlarm))
                        throw new InvalidOperationException("The original post-load did not publish the saved world alarm.");
                    Stage("verified original post-load published the saved world alarm");
                }
                else
                    FinishWorldFile();
                RequireSupportedCalls(nativeReaderHandle, "OnObjectGroupsPostLoad requires unsupported native services.");
                CheckSavedLookupFailure(scope);
                ManagedTaskBridge.CheckFailures();
                ResourceBridge.CheckFailures();
                Stage("completed managed post-load callbacks");
                if (Environment.GetEnvironmentVariable("OPENHOOD_SCOPED_SAVED_TASK_PROBE") != "1")
                {
                    InitializeSavedObjects(scope, initializationOrder, nativeReaderHandle, newScripts);
                    if (newScripts.Count != 0)
                        boundOrder = WithoutFailedScripts(scope, boundOrder);
                    CompleteSavedPendingAdds(scope, boundOrder, nativeReaderHandle);
                    Volatile.Write(ref scope.Prepared, true);
                    retained = true;
                    return true;
                }
                if (household == null)
                    throw new InvalidOperationException("The probe needs a save with a played household.");
                var marker = ProbeSavedFamilySelection(endLoadObjects.DeclaringType.Assembly, gameplay, proxies, household);
                PublishSavedProxies(scope, new[] { marker });
                if (SavedTaskResume.Enabled)
                    ProbeSavedTaskContinuations(scope, taskStacks);
                CheckSavedLookupFailure(scope);
                ManagedTaskBridge.CheckFailures();
                ResourceBridge.CheckFailures();
                return false;
            }
            finally
            {
                if (!retained && ReleaseSavedObjects(nativeReaderHandle) != 1)
                    throw new InvalidOperationException("Could not release the saved world registry.");
                int saved = Volatile.Read(ref scope.QueriesWaitingForSavedPostLoad);
                int created = Volatile.Read(ref scope.QueriesWaitingForCreatedProxy);
                int placement = Volatile.Read(ref scope.QueriesWaitingForPlacement);
                if (saved != 0 || created != 0 || placement != 0)
                    Stage("saved queries awaiting InitObjects (" + saved + "), created proxy publication ("
                        + created + "), placement (" + placement + "); first awaiting InitObjects: "
                        + (Volatile.Read(ref scope.FirstSavedPostLoadQuery) ?? "none"));
            }
        }

        private static int ReleaseSavedObjects(uint nativeReaderHandle)
        {
            return TryReleaseSavedObjects(nativeReaderHandle, ManagedTaskBridge.RetireParked);
        }

        internal static ulong SavedHouseholdLot()
        {
            var scope = Volatile.Read(ref postLoadProxyScope);
            return scope == null ? 0 : scope.HasHome ? (ulong)ReadField(scope.Household, "mLotId") : scope.StartLot;
        }

        internal static bool HasPreparedSave()
        {
            SavedProxyScope scope = Volatile.Read(ref postLoadProxyScope);
            return scope != null && Volatile.Read(ref scope.Prepared);
        }

        internal static bool HasPendingSavedActivation()
        {
            var scope = Volatile.Read(ref postLoadProxyScope);
            return scope != null && Volatile.Read(ref scope.Prepared) && scope.Activation.ScenePending;
        }

        private static int TryReleaseSavedObjects(uint nativeReaderHandle, Action<ulong, Thread> retire)
        {
            SavedProxyScope scope = Volatile.Read(ref postLoadProxyScope);
            if (scope == null || nativeReaderHandle == 0 || scope.Reader != nativeReaderHandle)
                return 0;
            lock (scope.Workers)
            {
                if (!ReferenceEquals(Volatile.Read(ref postLoadProxyScope), scope))
                    return 0;
                try
                {
                    foreach (var worker in scope.Workers)
                        retire(worker.Key, worker.Value);
                    if (Interlocked.CompareExchange(ref postLoadProxyScope, null, scope) != scope)
                        return 0;
                    if (scope.Readiness != null)
                        scope.Readiness.Rollback();
                    return 1;
                }
                catch (Exception error)
                {
                    Interlocked.CompareExchange(ref scope.LookupFailure, error, null);
                    return 0;
                }
            }
        }

        private static void RegisterSavedSpatialTargets(Assembly gameplay, SavedProxyScope scope,
            Func<ulong, int> registerHuman, Func<ulong, uint, int> registerLittleDog)
        {
            const BindingFlags fields = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
            var simType = gameplay.GetType("Sims3.Gameplay.Actors.Sim", true);
            var descriptionField = simType.GetField("mSimDescription", fields);
            var flagsField = descriptionField == null ? null : descriptionField.FieldType.GetField("mSimFlags", fields);
            if (flagsField == null || !flagsField.FieldType.IsEnum)
                throw new InvalidOperationException("The original saved Sim species field is unavailable.");
            uint speciesMask = Convert.ToUInt32(Enum.Parse(flagsField.FieldType, "SpeciesMask"));
            uint human = Convert.ToUInt32(Enum.Parse(flagsField.FieldType, "Human"));
            uint littleDog = Convert.ToUInt32(Enum.Parse(flagsField.FieldType, "LittleDog"));

            int markedHumans = 0;
            int markedLittleDogs = 0;
            foreach (var entry in scope.Proxies)
            {
                object target = scope.Target.GetValue(entry.Value, null);
                if (target == null || target.GetType() != simType)
                    continue;
                object description = descriptionField.GetValue(target);
                if (description == null)
                    continue;

                uint rawFlags = Convert.ToUInt32(flagsField.GetValue(description));
                uint species = rawFlags & speciesMask;
                int status;
                if (species == human)
                {
                    status = registerHuman(entry.Key);
                    if (status == 1)
                        ++markedHumans;
                }
                else if (species == littleDog)
                {
                    status = registerLittleDog(entry.Key, rawFlags);
                    if (status == 1)
                        ++markedLittleDogs;
                }
                else
                    continue;

                if (status != 0 && status != 1)
                    throw new InvalidOperationException("Unable to register the saved Sim spatial shape.");
            }
            Stage("registered saved human spatial shapes (" + markedHumans + ")");
            Stage("registered saved little dog spatial shapes (" + markedLittleDogs + ")");
        }

        private sealed class SavedStackLoader
        {
            private readonly Array contexts;
            private readonly object invalidContext;
            private readonly MethodInfo loadStack;
            private readonly FieldInfo savedContext, resetSavedObject;
            private int attached, rejected, empty;

            internal SavedStackLoader(Type manager, Type proxyType, Array contexts, object invalidContext)
            {
                if (contexts == null)
                    throw new InvalidOperationException("Saved script bindings reference a missing task-state table.");
                this.contexts = contexts;
                this.invalidContext = invalidContext;
                const BindingFlags instance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
                const BindingFlags statics = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
                loadStack = manager.GetMethod("LoadObjectStack", statics, null, new[] { proxyType, typeof(int) }, null);
                savedContext = proxyType.GetField("mSavedTaskContext", instance);
                resetSavedObject = proxyType.GetField("mResetSavedObject", instance);
                if (loadStack == null || loadStack.ReturnType != typeof(bool) || savedContext == null
                    || savedContext.FieldType != contexts.GetType().GetElementType()
                    || resetSavedObject == null || resetSavedObject.FieldType != typeof(bool))
                    throw new InvalidOperationException("The original ScriptProxy task-stack attachment is unavailable.");
            }

            internal void Attach(int slot, object proxy)
            {
                if (slot >= contexts.Length)
                    throw new InvalidOperationException("A saved script binding references an invalid task-stack slot.");
                object expected = contexts.GetValue(slot);
                if (savedContext.GetValue(proxy) != null)
                    throw new InvalidOperationException("The proxy already owns a saved task context.");
                bool loaded = (bool)loadStack.Invoke(null, new[] { proxy, (object)slot });
                object actual = savedContext.GetValue(proxy);
                if (contexts.GetValue(slot) != null)
                    throw new InvalidOperationException("The original loader left the saved context in its slot.");
                if (expected == null)
                {
                    if (actual != null || (!loaded && !(bool)resetSavedObject.GetValue(proxy)))
                        throw new InvalidOperationException("Unexpected attachment for an empty saved task slot.");
                    ++empty;
                    return;
                }
                if (ReferenceEquals(expected, invalidContext))
                {
                    if (loaded || actual != null || !(bool)resetSavedObject.GetValue(proxy))
                        throw new InvalidOperationException("The original loader did not mark the rejected context for reset.");
                    ++rejected;
                    return;
                }
                if (!loaded || !ReferenceEquals(actual, expected))
                    throw new InvalidOperationException("The saved context did not transfer to its original proxy.");
                ++attached;
            }
            internal void Report()
            {
                Stage("attached saved task contexts during binding (" + attached + " attached, "
                    + rejected + " rejected and marked for reset, " + empty + " empty slots)");
            }
        }

        private static MethodInfo GetObjectStackRestore()
        {
            var manager = endLoadObjects.DeclaringType.Assembly.GetType("ScriptCore.LoadSaveManager", true);
            var restore = manager.GetMethod("RestoreObjectStack", BindingFlags.NonPublic | BindingFlags.Static,
                null, new Type[] { typeof(ulong) }, null);
            if (restore == null || restore.ReturnType != typeof(bool))
                throw new MissingMethodException(manager.FullName, "RestoreObjectStack");
            return restore;
        }

        private static void RestoreInitialStack(SavedProxyScope scope, MethodInfo restore, ulong id, object proxy)
        {
            if (ReadField(proxy, "mSavedTaskContext") == null)
            {
                if ((bool)restore.Invoke(null, new object[] { id }))
                    throw new InvalidOperationException("An empty saved stack unexpectedly restored.");
                return;
            }
            Thread worker = ManagedTaskBridge.RestoreBeforeFirstPermit(id, proxy, () =>
            {
                bool restored = (bool)restore.Invoke(null, new object[] { id });
                if (ReadField(proxy, "mSavedTaskContext") != null)
                    throw new InvalidOperationException("RestoreObjectStack left the context on the proxy.");
                return restored;
            });
            if (worker == null)
                return;
            lock (scope.Workers)
                scope.Workers.Add(id, worker);
        }

        private static void InitializeSavedObjects(SavedProxyScope scope, ulong[] order, uint nativeReaderHandle,
            Dictionary<ulong, string> newScripts)
        {
            if (BeginSavedInitialization(nativeReaderHandle) != 1)
                throw new InvalidOperationException("The saved native reader cannot enter initialization.");
            Volatile.Write(ref scope.InitializingSavedObjects, true);
            var restore = GetObjectStackRestore();
            int completed = 0;
            int scriptErrors = 0;
            for (int index = 0; index < order.Length; ++index)
            {
                ulong id = order[index];
                object proxy;
                if (scope.NewGame || newScripts.ContainsKey(id))
                {
                    if (StartWorldScript(scope, restore, id, newScripts, index, order.Length))
                        ++completed;
                    continue;
                }
                lock (scope.Proxies)
                {
                    if (scope.RemovedSaved.Contains(id))
                        continue;
                    proxy = scope.Proxies[id];
                }
                object target = scope.Target.GetValue(proxy, null);
                string context = "InitObjects " + (index + 1) + "/" + order.Length + " GUID "
                    + id.ToString("X16") + " " + (target == null ? "<null>" : target.GetType().FullName);
                try
                {
                    ScoutStep(context);
                    bool ended = ManagedTaskBridge.RunInitialization(id, () =>
                    {
                        if (ManagedTaskBridge.CurrentTask() != id)
                            throw new InvalidOperationException("The PostLoad task identity differs from its object.");
                        try { new ScriptErrorObserver(proxy).PostLoad(); }
                        catch (InvalidOperationException error)
                        {
                            // The bridge keeps the first failure, which would end the scouting run.
                            if (!LiveContinueRequested() || ManagedTaskBridge.Initialization.Waited(error))
                                throw;
                            ContinueOrStop(error.Message);
                            ++scriptErrors;
                            Console.Error.WriteLine("SCOUT_ERROR step=" + context + " error=" + error);
                        }
                    });
                    CheckSavedLookupFailure(scope);
                    ResourceBridge.CheckFailures();
                    if (CanPostLoad(nativeReaderHandle) != 1)
                        ContinueOrStop("PostLoad requested an unsupported native operation.");
                    if (!ended)
                    {
                        DropWaitingProxy(scope, id);
                        Stage(context + " waited in PostLoad and lost its script");
                        continue;
                    }
                    if (FindBoundSavedProxy(scope, id) != null)
                        RestoreInitialStack(scope, restore, id, proxy);
                    if (CanPostLoad(nativeReaderHandle) != 1)
                        ContinueOrStop("RestoreObjectStack requested an unsupported native operation.");
                    ++completed;
                }
                catch (Exception error)
                {
                    if (LiveContinueRequested())
                    {
                        ContinueOrStop(error.Message);
                        ++scriptErrors;
                        Console.Error.WriteLine("SCOUT_ERROR step=" + context + " error=" + error);
                        continue;
                    }
                    Stage(context + " stopped: " + error.GetBaseException().Message);
                    StageSavedStacks();
                    throw new InvalidOperationException(context, error);
                }
            }
            Volatile.Write(ref scope.InitializingSavedObjects, false);
            Stage("completed original InitObjects callbacks (" + completed + ")");
            if (scriptErrors != 0)
                Stage("this scouting run passed over " + scriptErrors + " failures of PostLoad");
            if (newScripts.Count != 0)
                ReportFailedScripts(scope);
            StageSavedStacks();
        }

        // The original marks an object whose PostLoad did not end as failed and only
        // releases its proxy. The native object stays, and nothing is disposed.
        private static void DropWaitingProxy(SavedProxyScope scope, ulong id)
        {
            lock (scope.Proxies)
                scope.RemovedSaved.Add(id);
            SavedTaskResume.Discard(id);
            if (scope.Readiness != null)
                scope.Readiness.Remove(id);
        }

        private static void StageSavedStacks()
        {
            if (!SavedTaskResume.Enabled)
                return;
            Stage("restored saved task stacks (" + SavedTaskResume.Accepted + " accepted, "
                + SavedTaskResume.Rejected + " rejected by the bridge)");
            foreach (string reason in SavedTaskResume.Rejections())
                Stage("saved task stack rejected: " + reason);
        }

        private static void CompleteSavedPendingAdds(SavedProxyScope scope, ulong[] boundOrder,
            uint nativeReaderHandle)
        {
            Type proxyType = scope.Target.DeclaringType;
            var executeType = proxyType.GetProperty("ExecuteType");
            var simulate = proxyType.GetMethod("Simulate", Type.EmptyTypes);
            if (executeType == null || simulate == null)
                throw new InvalidOperationException("The stock PendingAdds task registration contract is unavailable.");
            if (BeginSavedPendingAdds(nativeReaderHandle) != 1)
                throw new InvalidOperationException("The saved native reader cannot enter PendingAdds.");
            ScoutStep("PendingAdds");

            int parked = 0;
            int created = PublishSavedPendingAdds(scope, boundOrder, (id, proxy) =>
            {
                if (SavedTaskResume.IsScheduled(id))
                    return;
                int type = Convert.ToInt32(executeType.GetValue(proxy, null));
                if (type >= 2 && type <= 4)
                {
                    // The scripts of Sims wait for the first step of the clock.
                    if (scope.NewGame || !scope.Proxies.ContainsKey(id))
                    {
                        StartCreatedWorker(scope, id, proxy, type);
                        ++parked;
                        return;
                    }
                    Thread worker = ManagedTaskBridge.StartSaved(id, proxy);
                    lock (scope.Workers)
                        scope.Workers.Add(id, worker);
                    ++parked;
                }
            });
            CheckSavedLookupFailure(scope);
            ManagedTaskBridge.CheckFailures();
            ResourceBridge.CheckFailures();
            RequireSupportedCalls(nativeReaderHandle, "PendingAdds requested an unsupported native operation.");
            ulong[] published = scope.Published.ToArray();
            if (SetSavedPublicationOrder(nativeReaderHandle, published, published.Length) != 1)
                throw new InvalidOperationException("The saved native reader rejected the PendingAdds publication order.");
            scope.Readiness.CompletePublished(boundOrder);
            Stage("completed saved PendingAdds (" + scope.Promoted.Count + " saved proxies, "
                + created + " existing created proxies, " + parked + " new parked workers)");
            Stage("tracked saved startup barrier counter " + scope.Readiness.Pending);
        }

        private static int PublishSavedPendingAdds(SavedProxyScope scope, ulong[] boundOrder,
            Action<ulong, object> register)
        {
            // Factory rows registered during InitObjects precede the saved promotions in PendingAdds.
            ulong[] createdOrder;
            lock (scope.Created)
                createdOrder = scope.CreatedOrder.ToArray();
            var insertionOrder = new ulong[checked(createdOrder.Length + boundOrder.Length)];
            Array.Copy(createdOrder, insertionOrder, createdOrder.Length);
            Array.Copy(boundOrder, 0, insertionOrder, createdOrder.Length, boundOrder.Length);
            lock (scope.Proxies)
            {
                if (scope.Promoted != null)
                    throw new InvalidOperationException("Saved PendingAdds has already started.");
                scope.Promoted = new Dictionary<ulong, object>(boundOrder.Length);
            }

            int created = 0;
            foreach (ulong id in GetSavedInitializationOrder(insertionOrder))
            {
                object proxy;
                if (!scope.Proxies.TryGetValue(id, out proxy))
                {
                    CreatedProxy entry;
                    lock (scope.Created)
                        scope.Created.TryGetValue(id, out entry);
                    if (entry == null || !entry.Ready || scope.Target.GetValue(entry.Proxy, null) == null)
                        throw new InvalidOperationException("Created proxy is unavailable in PendingAdds: " + id.ToString("X16") + ".");
                    scope.Published.Add(id);
                    if (entry.RegisterOnLoad)
                        register(id, entry.Proxy);
                    ++created;
                    continue;
                }
                lock (scope.Proxies)
                    if (scope.RemovedSaved.Contains(id))
                        continue;

                // The native pass captures Target before inserting the ITask into ObjectMap.
                scope.Target.GetValue(proxy, null);
                lock (scope.Proxies)
                    scope.Promoted.Add(id, proxy);
                scope.Published.Add(id);
                register(id, proxy);
            }
            return created;
        }

        private static void ProbeSavedTaskContinuations(SavedProxyScope scope,
            Dictionary<int, object> taskStacks)
        {
            const int maxProbeTicks = 256;
            var promoted = new Dictionary<ulong, object>();
            foreach (object proxy in taskStacks.Values)
            {
                object saved = ReadField(proxy, "mSavedTaskContext");
                if (saved == null)
                    continue;
                // The probe waits only for stacks that resume on their own within its window.
                object ticks = ReadField(ReadField(saved, "mTaskContext"), "mSleepTicks");
                if (!(ticks is int) || (int)ticks < -1 || (int)ticks >= maxProbeTicks)
                    continue;

                Type type = proxy.GetType();
                var id = (ulong)ReadField(type.GetProperty("ObjectId").GetValue(proxy, null), "mValue");
                object bound;
                if (!scope.Proxies.TryGetValue(id, out bound) || !ReferenceEquals(bound, proxy))
                    throw new InvalidOperationException("The saved task is not a bound proxy.");
                promoted.Add(id, proxy);
            }

            if (promoted.Count == 0)
                throw new InvalidOperationException("No saved stacks resume within the diagnostic window.");
            var restore = GetObjectStackRestore();
            foreach (var entry in promoted)
            {
                object proxy = entry.Value;
                Type type = proxy.GetType();
                new ScriptErrorObserver(proxy).PostLoad();
                object execution = type.GetProperty("ExecuteType").GetValue(proxy, null);
                int kind = Convert.ToInt32(execution);
                if (kind < 2 || kind > 4)
                    throw new InvalidOperationException("The saved proxy is not a runnable task: " + execution + ".");

                RestoreInitialStack(scope, restore, entry.Key, proxy);
                if (!SavedTaskResume.IsScheduled(entry.Key))
                    throw new InvalidOperationException("The scoped saved stack was not restored: " + entry.Key.ToString("X16") + ".");
            }
            Stage("restored scoped object stacks before first dispatch (" + promoted.Count + ")");
            PublishSavedProxies(scope, promoted);
            int expected = SavedTaskResume.Accepted;
            StageSavedStacks();

            const int maxProbePermits = 8192;
            int remainingPermits = maxProbePermits;
            long first = ManagedTaskBridge.Now();
            int probeTimeout = ManagedTaskBridge.StartupTimeoutMillis();
            for (long elapsed = 0; elapsed <= maxProbeTicks && remainingPermits > 0; ++elapsed)
            {
                // Original initialization can queue PostLoad work without an
                // animation phase. Its requests reach SACS on a later advancing
                // step. This probe drives only the saved continuation dispatcher.
                if (elapsed > 0)
                    AdvanceSavedSacsFrame();
                int dispatched = ManagedTaskBridge.AdvanceAtMost(first + elapsed, remainingPermits, probeTimeout);
                remainingPermits -= dispatched;
                ManagedTaskBridge.VerifySimClock();
                ResourceBridge.CheckFailures();
                if (SavedTaskResume.Continued == expected && HasPendingSavedSacs() == 0)
                {
                    Stage(ManagedTaskBridge.PassProfile());
                    Stage("entered saved stack continuations by their deadlines (" + expected + ")");
                    return;
                }
            }
            throw new InvalidOperationException("Saved continuations reached their deadlines: "
                + SavedTaskResume.Continued + "/" + expected + "."
                + (HasPendingSavedSacs() != 0 ? " SACS transitions remain queued." : ""));
        }

        private static void AdvanceSavedSacsFrame()
        {
            ulong transitions = UpdateSavedSacs();
            if (transitions != 0)
                Stage("applied scoped SACS frame transitions (" + transitions + ")");
        }

        private sealed class ScriptErrorObserver
        {
            private readonly object proxy;
            private Exception firstError;

            internal ScriptErrorObserver(object proxy)
            {
                this.proxy = proxy;
            }

            private static readonly object listeners = new object();

            public void Capture(object source, Exception error)
            {
                if (ReferenceEquals(proxy, source))
                    Interlocked.CompareExchange(ref firstError, error, null);
            }

            private T Observe<T>(Func<T> invoke)
            {
                var trap = proxy.GetType().Assembly.GetType("ScriptCore.ExceptionTrap", false);
                if (trap == null)
                    return invoke();
                var field = trap.GetField("OnScriptError", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
                if (field == null)
                    return invoke();
                var capture = typeof(ScriptErrorObserver).GetMethod("Capture");
                var listener = Delegate.CreateDelegate(field.FieldType, this, capture);
                // Initialization may recursively create a child or yield to another
                // worker. Remove just this registration, even on exceptional exits.
                lock (listeners)
                    field.SetValue(null, Delegate.Combine((Delegate)field.GetValue(null), listener));
                try { return invoke(); }
                finally
                {
                    lock (listeners)
                        field.SetValue(null, Delegate.Remove((Delegate)field.GetValue(null), listener));
                }
            }

            internal bool CreateLogic(MethodInfo method, string name, ulong guid)
            {
                bool result = Observe(() => (bool)method.Invoke(proxy, new object[] { name }));
                // A player-installed error handler can report a failed initializer
                // while returning success. Keep the guest result and expose its cause.
                if (firstError != null)
                    Console.Error.WriteLine("Script initialization {0:X16} ({1}) reported: {2}", guid, name, firstError);
                return result;
            }

            internal void PostLoad()
            {
                Observe(() => proxy.GetType().GetMethod("PostLoad", Type.EmptyTypes).Invoke(proxy, null));
                if (firstError != null)
                    throw new InvalidOperationException("Original saved proxy PostLoad reported a script error.", firstError);
            }
        }

        private static void VerifySavedProxyLookup(Dictionary<ulong, object> proxies)
        {
            Assembly scriptCore = endLoadObjects.DeclaringType.Assembly;
            var simulator = scriptCore.GetType("ScriptCore.Simulator", true);
            var getTask = simulator.GetMethod("Simulator_GetTaskImpl",
                BindingFlags.Static | BindingFlags.NonPublic, null,
                new[] { typeof(ulong), typeof(bool) }, null);
            if (getTask == null)
                throw new MissingMethodException(simulator.FullName, "Simulator_GetTaskImpl");
            foreach (var entry in proxies)
            {
                if (!ReferenceEquals(entry.Value, getTask.Invoke(null, new object[] { entry.Key, true }))
                    || getTask.Invoke(null, new object[] { entry.Key, false }) != null)
                    throw new InvalidOperationException("The staged proxy lookup did not preserve identity and visibility.");
                return;
            }
            throw new InvalidOperationException("No script proxies were bound for the saved world.");
        }

        private static void CheckSavedLookupFailure(SavedProxyScope scope)
        {
            Exception failure = Volatile.Read(ref scope.LookupFailure);
            if (failure != null)
                throw new InvalidOperationException("Unable to resolve an object in the saved proxy registry.", failure);
        }

        private static void PublishSavedProxies(SavedProxyScope scope, IEnumerable<KeyValuePair<ulong, object>> entries)
        {
            lock (scope.Proxies)
            {
                var snapshot = scope.Promoted == null ? new Dictionary<ulong, object>()
                    : new Dictionary<ulong, object>(scope.Promoted);
                foreach (var entry in entries)
                    snapshot.Add(entry.Key, entry.Value);
                scope.Promoted = snapshot;
            }
        }

        private static object FindPublishedSavedProxy(SavedProxyScope scope, ulong id)
        {
            lock (scope.Proxies)
            {
                object proxy;
                return scope.Promoted != null && scope.Promoted.TryGetValue(id, out proxy) ? proxy : null;
            }
        }

        private static object FindBoundSavedProxy(SavedProxyScope scope, ulong id)
        {
            lock (scope.Proxies)
            {
                object proxy;
                return !scope.RemovedSaved.Contains(id) && scope.Proxies.TryGetValue(id, out proxy) ? proxy : null;
            }
        }

        private static int CreateSavedObjectProxy(ulong guid, IntPtr classBytes, UIntPtr classLength)
        {
            SavedProxyScope scope = Volatile.Read(ref postLoadProxyScope);
            ulong length = classLength.ToUInt64();
            if (scope == null || guid == 0 || guid == ulong.MaxValue
                || classBytes == IntPtr.Zero || length == 0 || length > int.MaxValue)
                return 0;

            CreatedProxy entry = null;
            bool published = false;
            try
            {
                var name = new byte[(int)length];
                Marshal.Copy(classBytes, name, 0, name.Length);
                string className = objectClassEncoding.GetString(name);
                Type proxyType = scope.Target.DeclaringType;
                const BindingFlags instance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
                var constructor = proxyType.GetConstructor(instance, null, Type.EmptyTypes, null);
                var objectId = proxyType.GetProperty("ObjectId", instance);
                var createLogic = proxyType.GetMethod("CreateLogic", instance, null, new[] { typeof(string) }, null);
                var executeType = proxyType.GetProperty("ExecuteType", instance);
                var targetProxy = scope.Target.PropertyType.GetProperty("Proxy");
                if (constructor == null || objectId == null || !objectId.CanRead || !objectId.CanWrite
                    || objectId.PropertyType.FullName != "Sims3.SimIFace.ObjectGuid"
                    || createLogic == null || createLogic.ReturnType != typeof(bool)
                    || executeType == null || targetProxy == null)
                    throw new InvalidOperationException("The original ScriptProxy creation contract is unavailable.");
                var guidConstructor = objectId.PropertyType.GetConstructor(new[] { typeof(ulong) });
                if (guidConstructor == null)
                    throw new MissingMethodException(objectId.PropertyType.FullName, ".ctor(ulong)");

                object proxy = constructor.Invoke(null);
                object identity = guidConstructor.Invoke(new object[] { guid });
                objectId.SetValue(proxy, identity, null);
                lock (scope.Created)
                {
                    if (scope.Proxies.ContainsKey(guid) || scope.Created.ContainsKey(guid))
                        return 0;
                    entry = new CreatedProxy(proxy);
                    scope.Created.Add(guid, entry);
                }

                // Init(false) can look up its own staged native identity and can create another object.
                // The original notes what a script throws here and destroys the object.
                try
                {
                    if (!ManagedTaskBridge.RunCreation(() =>
                        new ScriptErrorObserver(proxy).CreateLogic(createLogic, className, guid)))
                        return 0;
                }
                catch (TargetInvocationException error)
                {
                    ManagedTaskBridge.CallbackFailed("creation of " + className, guid, error);
                    return 0;
                }
                // A script can destroy its own object, which clears the proxy.
                lock (scope.Created)
                {
                    CreatedProxy current;
                    if (!scope.Created.TryGetValue(guid, out current) || !ReferenceEquals(current, entry))
                        return 0;
                }
                // The original asks for nothing but the answer. Any script logic will do,
                // the edited Sim is no game object. The rest guards this registry.
                object target = scope.Target.GetValue(proxy, null);
                string failed = target == null ? "the proxy has no script"
                    : !ReferenceEquals(targetProxy.GetValue(target, null), proxy) ? "the script has another proxy"
                    : !Equals(objectId.GetValue(proxy, null), identity) ? "the proxy has another object"
                    : null;
                if (failed != null)
                    throw new InvalidOperationException("Creation of " + className + " as object "
                        + guid.ToString("X16") + ", script "
                        + (target == null ? "<null>" : target.GetType().FullName) + ": " + failed + ".");
                int execution = Convert.ToInt32(executeType.GetValue(proxy, null));
                published = CompleteCreatedProxy(scope, guid, entry, execution);
                return published ? 1 : 0;
            }
            catch (Exception error)
            {
                Interlocked.CompareExchange(ref scope.LookupFailure, error, null);
                return 0;
            }
            finally
            {
                if (!published && entry != null)
                {
                    bool removed;
                    lock (scope.Created)
                    {
                        CreatedProxy current;
                        removed = scope.Created.TryGetValue(guid, out current)
                            && ReferenceEquals(current, entry) && scope.Created.Remove(guid);
                        if (removed)
                            scope.CreatedOrder.Remove(guid);
                    }
                    if (removed && scope.Readiness != null)
                        scope.Readiness.Remove(guid);
                }
            }
        }

        private static bool CompleteCreatedProxy(SavedProxyScope scope, ulong guid, CreatedProxy entry, int execution)
        {
            if (execution < 1 || execution > 4)
                return false;
            lock (scope.Workers)
            lock (scope.Created)
            {
                CreatedProxy current;
                if (!ReferenceEquals(Volatile.Read(ref postLoadProxyScope), scope)
                    || !scope.Created.TryGetValue(guid, out current) || !ReferenceEquals(current, entry)
                    || entry.Ready)
                    return false;

                // A synchronous CreateLogic does not add work to the loading barrier.
                if (scope.Readiness != null)
                    scope.Readiness.AddCreated(guid, false);
                if (Volatile.Read(ref scope.Promoted) == null)
                {
                    // The first PendingAdds walks creations and saved proxies together.
                    entry.RegisterOnLoad = execution != 1;
                    scope.CreatedOrder.Add(guid);
                }
                else if (execution != 1)
                {
                    // The worker waits for native publication. It cannot take a permit
                    // from the task which is still inside CreateObject.
                    StartCreatedWorker(scope, guid, entry.Proxy, execution);
                }
                entry.Ready = true;
                return true;
            }
        }

        private static void StartCreatedWorker(SavedProxyScope scope, ulong guid, object proxy, int execution)
        {
            lock (scope.Workers)
            {
                if (scope.Workers.ContainsKey(guid))
                    throw new InvalidOperationException("A worker already owns this object.");
                scope.Workers.Add(guid, ManagedTaskBridge.StartCreated(guid, proxy, execution));
            }
        }

        private static int RemoveSavedObjectProxy(ulong guid)
        {
            SavedProxyScope scope = Volatile.Read(ref postLoadProxyScope);
            if (scope == null)
                return 0;
            CreatedProxy created;
            lock (scope.Created)
            {
                if (scope.Created.TryGetValue(guid, out created))
                {
                    scope.Created.Remove(guid);
                    scope.CreatedOrder.Remove(guid);
                }
            }
            return created != null ? RetireObjectWorker(scope, guid, created.Proxy) : RemoveBoundSavedProxy(scope, guid);
        }

        private static int RemoveBoundSavedProxy(SavedProxyScope scope, ulong guid)
        {
            object proxy;
            lock (scope.Proxies)
            {
                if (!scope.Proxies.TryGetValue(guid, out proxy))
                {
                    // An earlier script of a new game destroys an object before
                    // its turn. The original then never creates its script.
                    if (scope.NewScripts == null || !scope.NewScripts.ContainsKey(guid) || !scope.RemovedSaved.Add(guid))
                        return 0;
                    if (scope.Readiness != null)
                        scope.Readiness.Remove(guid);
                    return 1;
                }
                if (!scope.RemovedSaved.Add(guid))
                    return 0;
                if (scope.Promoted != null && scope.Promoted.ContainsKey(guid))
                {
                    var snapshot = new Dictionary<ulong, object>(scope.Promoted);
                    snapshot.Remove(guid);
                    scope.Promoted = snapshot;
                }
            }
            return RetireObjectWorker(scope, guid, proxy);
        }

        private static int RetireObjectWorker(SavedProxyScope scope, ulong guid, object proxy)
        {
            try
            {
                // Objects without a script of their own are disposed as well.
                // Their Dispose can remove tasks that serve them.
                lock (scope.Workers)
                {
                    if (!scope.Workers.ContainsKey(guid))
                        SavedTaskResume.Discard(guid);
                    scope.RetiringWorkers.Enqueue(new KeyValuePair<ulong, IDisposable>(guid, (IDisposable)proxy));
                }
                if (ManagedTaskBridge.CurrentTask() == 0)
                    RetireDestroyedWorkers();
                if (scope.Readiness != null)
                    scope.Readiness.Remove(guid);
                return 1;
            }
            catch (Exception error)
            {
                Interlocked.CompareExchange(ref scope.LookupFailure, error, null);
                return 0;
            }
        }

        // The deleting script must first release its permit. Both self-removal
        // and removal of another sleeper can run managed reset handlers.
        internal static void RetireDestroyedWorkers()
        {
            var scope = Volatile.Read(ref postLoadProxyScope);
            if (scope == null || ManagedTaskBridge.ServingResets)
                return;
            lock (scope.Workers)
            {
                // OnReset and Dispose can request another removal. Append it
                // to this batch instead of recursively joining its worker.
                if (scope.DrainingRetirements || scope.RetiringWorkers.Count == 0)
                    return;
                scope.DrainingRetirements = true;
            }
            try
            {
                while (true)
                {
                    KeyValuePair<ulong, IDisposable> removal;
                    Thread worker;
                    lock (scope.Workers)
                    {
                        if (scope.RetiringWorkers.Count == 0)
                            return;
                        removal = scope.RetiringWorkers.Dequeue();
                        scope.Workers.TryGetValue(removal.Key, out worker);
                    }
                    if (worker != null)
                    {
                        ManagedTaskBridge.RetireRemoved(removal.Key, worker);
                        lock (scope.Workers)
                            scope.Workers.Remove(removal.Key);
                    }
                    ManagedTaskBridge.RunCleanup(removal.Value, removal.Key, removal.Value.Dispose);
                }
            }
            finally
            {
                lock (scope.Workers)
                    scope.DrainingRetirements = false;
            }
        }

        private static object FindCreatedProxy(SavedProxyScope scope, ulong guid, out bool ready)
        {
            lock (scope.Created)
            {
                CreatedProxy entry;
                bool exists = scope.Created.TryGetValue(guid, out entry);
                ready = exists && entry.Ready;
                return exists ? entry.Proxy : null;
            }
        }

        private static IntPtr FindSavedQuery(IntPtr typeToken, IntPtr ids, int count, int confirmedCount, out int status)
        {
            IntPtr result;
            ReadSavedQuery(typeToken, ids, count, confirmedCount, true, out result, out status);
            return result;
        }

        private static uint CountSavedQuery(IntPtr typeToken, IntPtr ids, int count, int confirmedCount,
            out int status)
        {
            IntPtr ignored;
            return ReadSavedQuery(typeToken, ids, count, confirmedCount, false, out ignored, out status);
        }

        private static uint ReadSavedQuery(IntPtr typeToken, IntPtr ids, int count, int confirmedCount,
            bool collect, out IntPtr result, out int status)
        {
            result = IntPtr.Zero;
            status = -1;
            SavedProxyScope scope = Volatile.Read(ref postLoadProxyScope);
            if (scope == null)
                return 0;
            try
            {
                if (count < 0 || count > int.MaxValue / sizeof(ulong) || (count != 0 && ids == IntPtr.Zero)
                    || confirmedCount < 0 || confirmedCount > count)
                    throw new InvalidOperationException("Invalid saved query candidate buffer.");
                if (typeToken == IntPtr.Zero)
                {
                    status = 0;
                    return 0;
                }
                var requestedType = OpaqueReferenceMarshaler.GetInstance(null)
                    .MarshalNativeToManaged(typeToken) as Type;
                if (requestedType == null)
                    throw new InvalidOperationException("Invalid saved query type token.");

                List<object> matches = null;
                uint matched = 0;
                ulong? firstSavedGuid = null;
                bool awaitingCreatedProxy = false;
                bool awaitingPlacement = false;
                for (int index = 0; index < count; ++index)
                {
                    ulong guid = unchecked((ulong)Marshal.ReadInt64(ids, index * sizeof(ulong)));
                    object proxy = FindPublishedSavedProxy(scope, guid);
                    bool registered = proxy != null;
                    if (!registered)
                        proxy = FindBoundSavedProxy(scope, guid);
                    bool staged = !registered && proxy != null;
                    if (!registered && !staged)
                    {
                        proxy = FindCreatedProxy(scope, guid, out registered);
                        if (proxy == null)
                            continue;
                    }
                    object target = scope.Target.GetValue(proxy, null);
                    if (!requestedType.IsInstanceOfType(target))
                        continue;
                    if (!registered)
                    {
                        if (staged && Volatile.Read(ref scope.InitializingSavedObjects))
                            continue;
                        if (staged)
                            firstSavedGuid = firstSavedGuid ?? guid;
                        else
                            awaitingCreatedProxy = true;
                        continue;
                    }
                    if (index >= confirmedCount)
                    {
                        awaitingPlacement = true;
                        continue;
                    }
                    ++matched;
                    if (collect)
                    {
                        if (matches == null)
                            matches = new List<object>();
                        matches.Add(target);
                    }
                }

                if (matches != null)
                {
                    Array array = Array.CreateInstance(requestedType, matches.Count);
                    for (int index = 0; index < matches.Count; ++index)
                        array.SetValue(matches[index], index);
                    result = OpaqueReferenceMarshaler.TransferResult(array);
                }
                if (firstSavedGuid.HasValue)
                {
                    if (Volatile.Read(ref scope.FirstSavedPostLoadQuery) == null)
                        Interlocked.CompareExchange(ref scope.FirstSavedPostLoadQuery,
                            (requestedType.FullName ?? requestedType.Name) + " GUID "
                            + firstSavedGuid.Value.ToString("X16"), null);
                    Interlocked.Increment(ref scope.QueriesWaitingForSavedPostLoad);
                }
                if (awaitingCreatedProxy)
                    Interlocked.Increment(ref scope.QueriesWaitingForCreatedProxy);
                if (awaitingPlacement)
                    Interlocked.Increment(ref scope.QueriesWaitingForPlacement);
                status = firstSavedGuid.HasValue || awaitingCreatedProxy || awaitingPlacement ? 1 : 0;
                return matched;
            }
            catch (Exception error)
            {
                Interlocked.CompareExchange(ref scope.LookupFailure, error, null);
                return 0;
            }
        }

        private static int CheckSlotPlacement(ulong child, ulong owner, uint name, out uint result)
        {
            result = 0;
            var scope = Volatile.Read(ref postLoadProxyScope);
            try
            {
                result = handToolPlacement(child, owner, name);
                return 1;
            }
            catch (Exception error)
            {
                // Never unwind through a native callback.
                if (scope != null)
                    Interlocked.CompareExchange(ref scope.LookupFailure, error, null);
                return 0;
            }
        }

        private static IntPtr FindSavedProxy(ulong guid, int preInit)
        {
            SavedProxyScope scope = Volatile.Read(ref postLoadProxyScope);
            if (scope == null)
                return IntPtr.Zero;
            try
            {
                object proxy = preInit != 0
                    ? FindBoundSavedProxy(scope, guid) : FindPublishedSavedProxy(scope, guid);
                if (proxy != null)
                    return OpaqueReferenceMarshaler.TransferResult(proxy);
                bool ready;
                proxy = FindCreatedProxy(scope, guid, out ready);
                return proxy != null && (ready || preInit != 0)
                    ? OpaqueReferenceMarshaler.TransferResult(proxy) : IntPtr.Zero;
            }
            catch (Exception error)
            {
                Interlocked.CompareExchange(ref scope.LookupFailure, error, null);
                return IntPtr.Zero;
            }
        }

        private static object GetSavedObjectReader(out MethodInfo item, out int count)
        {
            var readerField = beginLoadObjects.DeclaringType.GetField("mObjectGroupReader",
                BindingFlags.Static | BindingFlags.NonPublic);
            if (readerField == null)
                throw new MissingFieldException("ScriptCore.LoadSaveManager", "mObjectGroupReader");
            object reader = readerField.GetValue(null);
            if (reader == null)
                throw new InvalidOperationException("The saved object graph is unavailable.");
            Type type = reader.GetType();
            var countProperty = type.GetProperty("Count", typeof(int));
            item = type.GetMethod("get_Item", new[] { typeof(int) });
            if (countProperty == null || item == null)
                throw new InvalidOperationException("The saved object graph cannot be indexed.");
            count = (int)countProperty.GetValue(reader, null);
            return reader;
        }

        private static object VerifyHousehold(object reader, MethodInfo item, int count, int record,
            ulong householdId, ulong lotId, IntPtr memberIds, int memberCount)
        {
            if (record < 0 || record >= count)
                throw new InvalidOperationException("The saved household record is unavailable in the managed reader.");

            object household = item.Invoke(reader, new object[] { record });
            if (household == null || household.GetType().FullName != "Sims3.Gameplay.CAS.Household"
                || !Equals(ReadField(household, "mHouseholdId"), householdId)
                || (lotId != 0 && !Equals(ReadField(household, "mLotId"), lotId)))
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
            return household;
        }

        private static KeyValuePair<ulong, object> ProbeSavedFamilySelection(Assembly scriptCore, Assembly gameplay,
            Dictionary<ulong, object> proxies, object household)
        {
            Type markerType = gameplay.GetType("Sims3.Gameplay.Core.PlumbBob", true);
            Type actorType = gameplay.GetType("Sims3.Gameplay.Actors.Sim", true);
            Type proxyType = scriptCore.GetType("ScriptCore.ScriptProxy", true);
            var target = proxyType.GetProperty("Target");
            var postLoad = proxyType.GetMethod("PostLoad", Type.EmptyTypes);
            var execution = proxyType.GetProperty("ExecuteType");
            var selectedActor = markerType.GetProperty("SelectedActor", BindingFlags.Public | BindingFlags.Static);
            var activeActor = actorType.GetProperty("ActiveActor", BindingFlags.Public | BindingFlags.Static);
            var activeHousehold = household.GetType().GetProperty("ActiveHousehold", BindingFlags.Public | BindingFlags.Static);
            var singleton = markerType.GetField("sSingleton", BindingFlags.NonPublic | BindingFlags.Static);
            if (target == null || postLoad == null || postLoad.ReturnType != typeof(void)
                || execution == null || !execution.PropertyType.IsEnum || selectedActor == null
                || activeActor == null || activeHousehold == null || singleton == null)
                throw new InvalidOperationException("The stock saved actor selection contract is unavailable.");

            object markerProxy = null;
            object marker = null;
            ulong markerId = 0;
            foreach (var entry in proxies)
            {
                object logic = target.GetValue(entry.Value, null);
                if (logic == null || logic.GetType() != markerType)
                    continue;
                if (markerProxy != null)
                    throw new InvalidOperationException("Multiple saved actor selection markers.");
                markerProxy = entry.Value;
                markerId = entry.Key;
                marker = logic;
            }
            if (marker == null)
                throw new InvalidOperationException("The save has no actor selection marker.");
            object actor = ReadField(marker, "mSelectedActor");
            if (actor == null)
                throw new InvalidOperationException("The saved actor selection marker has no selected actor.");
            object description = ReadField(actor, "mSimDescription");
            var members = ReadField(ReadField(household, "mMembers"), "mAllSimDescriptions") as IList;
            bool isMember = false;
            if (members != null)
            {
                foreach (object member in members)
                    isMember |= ReferenceEquals(member, description);
            }
            if (description == null || !ReferenceEquals(ReadField(description, "mSim"), actor)
                || !ReferenceEquals(ReadField(description, "mHousehold"), household)
                || !isMember)
                throw new InvalidOperationException("The selected saved actor is outside the verified household.");

            object currentMarker = singleton.GetValue(null);
            if (currentMarker != null && !ReferenceEquals(currentMarker, marker))
                throw new InvalidOperationException("The active actor marker differs from the saved instance.");
            Stage("verified the saved actor selection belongs to the restored household");
            // The save probe can exercise this callback without dispatching saved task stacks.
            if (currentMarker == null)
                postLoad.Invoke(markerProxy, null);
            string kind = Enum.GetName(execution.PropertyType, execution.GetValue(markerProxy, null));
            bool markerPublished = ReferenceEquals(singleton.GetValue(null), marker);
            bool actorSelected = ReferenceEquals(selectedActor.GetValue(null, null), actor)
                && ReferenceEquals(activeActor.GetValue(null, null), actor);
            bool familyActive = ReferenceEquals(activeHousehold.GetValue(null, null), household);
            if (kind != "None" || !markerPublished || !actorSelected || !familyActive)
                throw new InvalidOperationException("Stock proxy startup did not publish the saved selection (execute type "
                    + kind + ", marker " + markerPublished + ", actor " + actorSelected + ", family " + familyActive + ").");
            Stage("verified original proxy post-load published the saved actor and household");
            return new KeyValuePair<ulong, object>(markerId, markerProxy);
        }

        private static Dictionary<ulong, object> BindSavedProxies(object reader, MethodInfo item, int count,
            IntPtr scriptBindings, int bindingCount, Dictionary<int, object> taskStacks,
            Array contexts, object invalidContext, WorldReadyBarrier readiness, out ulong[] boundOrder)
        {
            const int bindingSize = sizeof(ulong) + sizeof(uint) + sizeof(int);
            if (bindingCount < 0 || bindingCount > count || bindingCount > int.MaxValue / bindingSize
                || (bindingCount != 0 && scriptBindings == IntPtr.Zero))
                throw new InvalidOperationException("Invalid saved script binding table.");

            Type manager = beginLoadObjects.DeclaringType;
            Type proxyType = manager.Assembly.GetType("ScriptCore.ScriptProxy", true);
            const BindingFlags instance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
            var proxyConstructor = proxyType.GetConstructor(instance, null, Type.EmptyTypes, null);
            var objectId = proxyType.GetProperty("ObjectId", instance);
            if (proxyConstructor == null || objectId == null || !objectId.CanRead || !objectId.CanWrite
                || objectId.PropertyType.FullName != "Sims3.SimIFace.ObjectGuid")
                throw new InvalidOperationException("The stock ScriptProxy identity contract is unavailable.");
            var guidConstructor = objectId.PropertyType.GetConstructor(new[] { typeof(ulong) });
            var bind = manager.GetMethod("BindLoadedObject", BindingFlags.Static | BindingFlags.NonPublic,
                null, new[] { proxyType, typeof(uint) }, null);
            if (guidConstructor == null || bind == null || bind.ReturnType != typeof(bool))
                throw new MissingMethodException(manager.FullName, "BindLoadedObject(ScriptProxy, uint)");

            var proxies = new Dictionary<ulong, object>(bindingCount);
            SavedStackLoader stacks = null;
            boundOrder = new ulong[bindingCount];
            for (int index = 0; index < bindingCount; ++index)
            {
                int offset = index * bindingSize;
                ulong guid = unchecked((ulong)Marshal.ReadInt64(scriptBindings, offset));
                uint record = unchecked((uint)Marshal.ReadInt32(scriptBindings, offset + sizeof(ulong)));
                int taskStack = Marshal.ReadInt32(scriptBindings, offset + sizeof(ulong) + sizeof(uint));
                if (guid == 0 || record >= (uint)count || taskStack < -1 || proxies.ContainsKey(guid)
                    || (taskStack >= 0 && taskStacks.ContainsKey(taskStack)))
                    throw new InvalidOperationException("An invalid script reference occurred after " + index + " bindings.");
                try
                {
                    if (item.Invoke(reader, new object[] { (int)record }) == null)
                        throw new InvalidOperationException("A saved script object is missing after " + index + " bindings.");
                    object proxy = proxyConstructor.Invoke(null);
                    object identity = guidConstructor.Invoke(new object[] { guid });
                    objectId.SetValue(proxy, identity, null);
                    if (!(bool)bind.Invoke(null, new object[] { proxy, record })
                        || !Equals(objectId.GetValue(proxy, null), identity))
                        throw new InvalidOperationException("Stock script binding failed after " + index + " bindings.");
                    proxies.Add(guid, proxy);
                    readiness.AddSaved(guid);
                    boundOrder[index] = guid;
                    if (taskStack >= 0)
                    {
                        if (stacks == null)
                            stacks = new SavedStackLoader(manager, proxyType, contexts, invalidContext);
                        stacks.Attach(taskStack, proxy);
                        taskStacks.Add(taskStack, proxy);
                    }
                }
                catch (TargetInvocationException error)
                {
                    throw new InvalidOperationException("Stock script binding threw for " + guid.ToString("X16")
                        + " after " + index + " bindings.", error.InnerException ?? error);
                }
            }
            if (stacks != null)
                stacks.Report();
            return proxies;
        }

        private static ulong[] GetSavedInitializationOrder(ulong[] boundOrder)
        {
            // Growth thresholds observed for the Steam 1.67.2 initialization table.
            // The final threshold exceeds the maximum number of rows in our binding buffer.
            int[] capacities = { 1, 2, 5, 11, 23, 47, 97, 199, 409, 823, 1741, 3739, 7517, 15173,
                30727, 62233, 126271, 256279, 520241, 1056323, 2144977, 4355707, 8844859,
                17961079, 36473443, 74066549, 150406843 };
            int capacity = 0;
            int[] heads = new int[capacities[capacity]];
            int[] next = new int[boundOrder.Length];
            for (int index = 0; index < boundOrder.Length; ++index)
            {
                if (index == heads.Length)
                {
                    var grown = new int[capacities[++capacity]];
                    foreach (int head in heads)
                    {
                        int row = head;
                        while (row != 0)
                        {
                            int following = next[row - 1];
                            PrependSavedInitializationRow(boundOrder, grown, next, row);
                            row = following;
                        }
                    }
                    heads = grown;
                }
                PrependSavedInitializationRow(boundOrder, heads, next, index + 1);
            }
            var result = new ulong[boundOrder.Length];
            int output = 0;
            foreach (int head in heads)
                for (int row = head; row != 0; row = next[row - 1])
                    result[output++] = boundOrder[row - 1];
            return result;
        }

        private static void PrependSavedInitializationRow(ulong[] guids, int[] heads, int[] next, int row)
        {
            uint lowGuid = unchecked((uint)guids[row - 1]);
            int bucket = (int)(lowGuid % (uint)heads.Length);
            next[row - 1] = heads[bucket];
            heads[bucket] = row;
        }

        [ThreadStatic]
        private static Dictionary<Type, Dictionary<string, FieldInfo>> reflectionFields;

        internal static void ClearReflectionCache()
        {
            reflectionFields = null;
        }

        internal static object ReadField(object owner, string name)
        {
            const BindingFlags flags = BindingFlags.DeclaredOnly | BindingFlags.Instance
                | BindingFlags.Public | BindingFlags.NonPublic;
            var runtime = owner == null ? null : owner.GetType();
            if (runtime != null)
            {
                if (reflectionFields == null)
                    reflectionFields = new Dictionary<Type, Dictionary<string, FieldInfo>>();
                Dictionary<string, FieldInfo> fields;
                if (!reflectionFields.TryGetValue(runtime, out fields))
                {
                    fields = new Dictionary<string, FieldInfo>(StringComparer.Ordinal);
                    reflectionFields.Add(runtime, fields);
                }
                FieldInfo field;
                if (fields.TryGetValue(name, out field))
                    return field.GetValue(owner);
                for (Type type = runtime; type != null; type = type.BaseType)
                {
                    field = type.GetField(name, flags);
                    if (field == null)
                        continue;
                    fields.Add(name, field);
                    return field.GetValue(owner);
                }
            }
            throw new InvalidOperationException("A required managed field is unavailable: " + name);
        }

        private static void WaitForProfile()
        {
            Stage("wait for Tracy capture");
            try
            {
                if (StartProfile() != 1)
                    throw new InvalidOperationException("Rebuild the generated native DLL with -p oh-scriptcore --features tracy.");

                string ready = Environment.GetEnvironmentVariable("OPENHOOD_BOOT_TRACY_READY");
                if (!string.IsNullOrEmpty(ready))
                    System.IO.File.Open(ready, System.IO.FileMode.CreateNew, System.IO.FileAccess.Write).Dispose();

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
            // The host does not check visibility: the ProfilerUtils constructor is private.
            Activator.CreateInstance(assembly.GetType(name, true), true);
            ManagedTaskBridge.CheckFailures();
            ResourceBridge.CheckFailures();
        }

        // TS3W creates EventQueueInitializer with its other host script objects.
        // Its type initializer publishes the EventQueue constructor. Without it
        // a state machine client acquired at run time has no event queue, so a
        // yielding state request returns at once instead of waiting.
        private static void PublishEventQueueFactory(Assembly scriptCore)
        {
            Construct(scriptCore, "ScriptCore.EventQueueInitializer");
            if (!(AppDomain.CurrentDomain.GetData("EventQueueCtor") is ConstructorInfo))
                throw new InvalidOperationException("ScriptCore did not publish the event queue constructor.");
        }

        // SimIFace answers every roll with zero while no generator is published.
        // A zero passes every chance test, however small the chance.
        private static void PublishRandomGenerator(Assembly scriptCore)
        {
            Construct(scriptCore, "ScriptCore.Random");
            if (AppDomain.CurrentDomain.GetData("RandomGen") == null)
                throw new InvalidOperationException("ScriptCore did not publish the script random generator.");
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

        internal static void Stage(string name)
        {
            Console.Out.WriteLine("BOOT_STAGE\t" + name);
            Console.Out.Flush();
        }
    }
}
