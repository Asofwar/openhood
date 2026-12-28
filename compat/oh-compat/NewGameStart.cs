using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace OpenHood.Compat
{
    // Starts a game in an installed world that no save holds yet. The steps
    // before the first object are those of a save. Then the objects of the
    // global layer take their records, and all others get a new script of the
    // class their container names.
    public static partial class BootTrace
    {
        private static readonly ReadNewGameObjects newGameReader = ReadNewGame;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ReadNewGameObjects(uint streamHandle, uint nativeReaderHandle,
            IntPtr scriptBindings, int bindingCount, ulong globalGroup, IntPtr lots, int lotCount,
            IntPtr layers, int layerCount, IntPtr newScripts, int newScriptCount);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_enable_new_game_reader", ExactSpelling = true)]
        private static extern int EnableNewGameReader(IntPtr callback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_start_new_game", ExactSpelling = true)]
        private static extern int StartNewGame();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_start_lot", ExactSpelling = true)]
        private static extern ulong StartLot();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_world_script_failed", ExactSpelling = true)]
        private static extern int DropFailedScript(ulong guid);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_unsupported_call_count", ExactSpelling = true)]
        private static extern long UnsupportedCalls(uint nativeReaderHandle);

        private static bool NewGameRequested()
        {
            return string.IsNullOrEmpty(Environment.GetEnvironmentVariable("OPENHOOD_BOOT_SAVE"))
                && !string.IsNullOrEmpty(Environment.GetEnvironmentVariable("OPENHOOD_BOOT_WORLD"));
        }

        private static byte[] CheckNewGame(Assembly scriptCore)
        {
            EnableWorldObjects(scriptCore);
            if (EnableNewGameReader(Marshal.GetFunctionPointerForDelegate(newGameReader)) != 1)
                throw new InvalidOperationException("Unable to initialize the reader of a new game.");
            Stage("start a new game in the installed world");
            int status = StartNewGame();
            if (savedObjectReadFailure != null)
                throw new InvalidOperationException("The start of the new game stopped.", savedObjectReadFailure);
            if (status != 1 || !HasPreparedSave())
                return Encoding.UTF8.GetBytes("The installed world did not start a new game.");
            var scope = Volatile.Read(ref postLoadProxyScope);
            // The scripts can wait for a frame before the world is entered.
            if (LiveWindowRequested())
                scope.StartLot = StartLot();
            if (!TryEnterNewGame(scope))
                return Encoding.UTF8.GetBytes("The new game did not reach the choice of a household.");
            RegisterLiveSavedProfile();
            return new byte[0];
        }

        private static int ReadNewGame(uint streamHandle, uint nativeReaderHandle, IntPtr scriptBindings,
            int bindingCount, ulong globalGroup, IntPtr lots, int lotCount, IntPtr layers, int layerCount,
            IntPtr newScripts, int newScriptCount)
        {
            if (nativeReaderHandle == 0 || Interlocked.CompareExchange(ref readingSavedWorld, 1, 0) != 0)
                return 0;
            try
            {
                if (Volatile.Read(ref postLoadProxyScope) != null)
                    return 0;
                savedObjectReadFailure = null;
                var readiness = new WorldReadyBarrier();
                Assembly simInterface = Assembly.Load("SimIFace");
                Assembly gameplay = Assembly.Load("Sims3GameplaySystems");
                // The scripts to create join the barrier themselves, so nothing else is outstanding.
                BeginWorldLoad(simInterface, gameplay, globalGroup, lots, lotCount, 0, readiness);
                Stage("read the script objects of the global layer through LoadSaveManager.BeginLoadObjects");
                beginLoadObjects.Invoke(null, new object[] { streamHandle, nativeReaderHandle });
                MethodInfo item;
                int count;
                object reader = GetSavedObjectReader(out item, out count);
                object invalidContext;
                Array taskContexts = ReadSavedTaskState(out invalidContext);
                var taskStacks = new Dictionary<int, object>();
                ulong[] boundOrder;
                Dictionary<ulong, object> proxies = BindSavedProxies(reader, item, count, scriptBindings,
                    bindingCount, taskStacks, taskContexts, invalidContext, readiness, out boundOrder);
                Dictionary<ulong, string> classes;
                ulong[] order = ReadNewScripts(newScripts, newScriptCount, boundOrder, out classes);
                foreach (ulong id in classes.Keys)
                    readiness.AddCreated(id, true);
                Stage("bound the scripts of the global layer (" + proxies.Count + "), " + classes.Count
                    + " scripts to create");
                CreateObjectGroups(beginLoadObjects.DeclaringType, globalGroup, lots, lotCount, layers, layerCount);
                bool prepared = RunSavedObjectsPostLoad(proxies, taskStacks, order, GetSavedInitializationOrder(order),
                    nativeReaderHandle, null, gameplay, null, readiness, classes);
                return prepared ? SavedWorldPrepared : 0;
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

        // A row holds the GUID, the class name with its length in UTF-8 bytes, and
        // how many bound scripts the file has before it. The original queues both
        // kinds in one list in file order.
        private static ulong[] ReadNewScripts(IntPtr rows, int count, ulong[] bound, out Dictionary<ulong, string> classes)
        {
            const int guidSize = sizeof(ulong);
            int rowSize = guidSize + IntPtr.Size + 2 * sizeof(int);
            if (count < 0 || count > int.MaxValue / rowSize || (count != 0 && rows == IntPtr.Zero))
                throw new InvalidOperationException("Invalid table of scripts to create.");
            var known = new HashSet<ulong>(bound);
            classes = new Dictionary<ulong, string>(count);
            var order = new List<ulong>(checked(bound.Length + count));
            int next = 0;
            for (int index = 0; index < count; ++index)
            {
                IntPtr row = IntPtr.Add(rows, index * rowSize);
                ulong guid = unchecked((ulong)Marshal.ReadInt64(row));
                IntPtr name = Marshal.ReadIntPtr(row, guidSize);
                int length = Marshal.ReadInt32(row, guidSize + IntPtr.Size);
                int before = Marshal.ReadInt32(row, guidSize + IntPtr.Size + sizeof(int));
                if (guid == 0 || guid == ulong.MaxValue || !known.Add(guid) || name == IntPtr.Zero || length <= 0
                    || before < next || before > bound.Length)
                    throw new InvalidOperationException("Invalid script to create after " + index + " rows.");
                while (next < before)
                    order.Add(bound[next++]);
                var bytes = new byte[length];
                Marshal.Copy(name, bytes, 0, length);
                classes.Add(guid, objectClassEncoding.GetString(bytes));
                order.Add(guid);
            }
            while (next < bound.Length)
                order.Add(bound[next++]);
            return order.ToArray();
        }

        // The file has a managed group only for the global layer. The original asks
        // for the group of every manager once its contents are read, global first.
        private static void CreateObjectGroups(Type manager, ulong globalGroup, IntPtr lots, int lotCount,
            IntPtr layers, int layerCount)
        {
            const int lotRowSize = sizeof(ulong) + 2 * sizeof(int);
            MethodInfo create = manager.GetMethod("StaticCreateObjectGroup", BindingFlags.Static | BindingFlags.NonPublic
                | BindingFlags.Public, null, new[] { typeof(ulong) }, null);
            if (create == null)
                throw new MissingMethodException(manager.FullName, "StaticCreateObjectGroup(ulong)");
            if (layerCount < 0 || (layerCount != 0 && layers == IntPtr.Zero))
                throw new InvalidOperationException("Invalid table of layers.");
            var groups = new List<ulong> { globalGroup };
            for (int index = 0; index < lotCount; ++index)
                groups.Add(unchecked((ulong)Marshal.ReadInt64(lots, index * lotRowSize)));
            for (int index = 0; index < layerCount; ++index)
                groups.Add(unchecked((ulong)Marshal.ReadInt64(layers, index * sizeof(ulong))));
            foreach (ulong group in groups)
            {
                try { create.Invoke(null, new object[] { group }); }
                catch (TargetInvocationException error)
                {
                    ManagedTaskBridge.CallbackFailed("object group created", group, error);
                }
            }
            ManagedTaskBridge.CheckFailures();
            ResourceBridge.CheckFailures();
            Stage("created the object groups of the lots (" + lotCount + ") and of the layers (" + layerCount + ")");
        }

        /// Event 9. The scripts of a world file ask whether the game came from one.
        private static void FinishWorldFile()
        {
            NotifySavedWorld(Assembly.Load("SimIFace").GetType("Sims3.SimIFace.World", true), 9);
            Stage("delivered original World.OnFinishedLoadingWorldFile");
        }

        // Each object runs on its own permit: one with a record is told that it was
        // loaded, any other gets a script of its class. The original notes what a
        // script throws here and goes on with the next object.
        private static bool StartWorldScript(SavedProxyScope scope, MethodInfo restore, ulong id,
            Dictionary<ulong, string> newScripts, int index, int total)
        {
            object proxy;
            string className;
            bool create = newScripts.TryGetValue(id, out className);
            Type proxyType = scope.Target.DeclaringType;
            MethodInfo createLogic = null;
            if (create)
            {
                createLogic = proxyType.GetMethod("CreateLogic", BindingFlags.Instance | BindingFlags.Public
                    | BindingFlags.NonPublic, null, new[] { typeof(string) }, null);
                if (createLogic == null || createLogic.ReturnType != typeof(bool))
                    throw new MissingMethodException(proxyType.FullName, "CreateLogic(string)");
                proxy = NewScriptProxy(proxyType, id);
            }
            else
            {
                lock (scope.Proxies)
                {
                    if (scope.RemovedSaved.Contains(id))
                        return false;
                    proxy = scope.Proxies[id];
                }
                object target = scope.Target.GetValue(proxy, null);
                className = target == null ? "<null>" : target.GetType().FullName;
            }
            lock (scope.Proxies)
            {
                // Another object can remove this one before its turn.
                if (scope.RemovedSaved.Contains(id))
                    return false;
                if (create)
                    scope.Proxies.Add(id, proxy);
            }

            string context = "InitObjects " + (index + 1) + "/" + total + " GUID " + id.ToString("X16") + " " + className;
            long refused = UnsupportedCalls(scope.Reader);
            bool started = false;
            Exception failure = null;
            try
            {
                bool finished = ManagedTaskBridge.TryRunInitialization(id, () =>
                {
                    if (ManagedTaskBridge.CurrentTask() != id)
                        throw new InvalidOperationException("The task identity differs from its object.");
                    var observer = new ScriptErrorObserver(proxy);
                    try
                    {
                        if (create)
                            started = observer.CreateLogic(createLogic, className, id);
                        else
                        {
                            observer.PostLoad();
                            started = true;
                        }
                    }
                    catch (Exception error) { failure = error; }
                });
                started &= finished;
                if (failure != null)
                    ManagedTaskBridge.CallbackFailed("start of " + className, id, failure);
                CheckSavedLookupFailure(scope);
                ManagedTaskBridge.CheckFailures();
                ResourceBridge.CheckFailures();
                if (UnsupportedCalls(scope.Reader) != refused)
                {
                    CanPostLoad(scope.Reader);
                    Stage(context + " requested an unsupported native operation");
                    ContinueOrStop("A script of " + scope.Origin + " requested an unsupported native operation.");
                }
                if (started && !create && FindBoundSavedProxy(scope, id) != null)
                    RestoreInitialStack(scope, restore, id, proxy);
            }
            catch (Exception error)
            {
                Stage(context + " stopped: " + error.GetBaseException().Message);
                throw new InvalidOperationException(context, error);
            }
            if (started)
                return true;
            int failed;
            scope.FailedScripts.TryGetValue(className, out failed);
            scope.FailedScripts[className] = failed + 1;
            RemoveFailedScript(scope, id);
            return false;
        }

        private static object NewScriptProxy(Type proxyType, ulong id)
        {
            const BindingFlags instance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
            var constructor = proxyType.GetConstructor(instance, null, Type.EmptyTypes, null);
            var objectId = proxyType.GetProperty("ObjectId", instance);
            var guid = objectId == null ? null : objectId.PropertyType.GetConstructor(new[] { typeof(ulong) });
            if (constructor == null || guid == null)
                throw new InvalidOperationException("The original ScriptProxy creation contract is unavailable.");
            object proxy = constructor.Invoke(null);
            objectId.SetValue(proxy, guid.Invoke(new object[] { id }), null);
            return proxy;
        }

        /// The object stays in the world without a script.
        private static void RemoveFailedScript(SavedProxyScope scope, ulong id)
        {
            lock (scope.Proxies)
            {
                if (scope.RemovedSaved.Contains(id) || !scope.Proxies.Remove(id))
                    return;
            }
            scope.Readiness.Remove(id);
            if (DropFailedScript(id) != 1)
                Stage("the world has no script to take from object " + id.ToString("X16"));
        }

        private static ulong[] WithoutFailedScripts(SavedProxyScope scope, ulong[] order)
        {
            lock (scope.Proxies)
                return Array.FindAll(order, scope.Proxies.ContainsKey);
        }

        private static void ReportFailedScripts(SavedProxyScope scope)
        {
            int total = 0;
            foreach (var failed in scope.FailedScripts)
            {
                Stage("NEW_SCRIPT_NOT_STARTED " + failed.Key + " " + failed.Value);
                total += failed.Value;
            }
            Stage("scripts of " + scope.Origin + " that did not start (" + total + ")");
        }

        private static bool TryEnterNewGame(SavedProxyScope scope)
        {
            Type world = Assembly.Load("SimIFace").GetType("Sims3.SimIFace.World", true);
            Type gameStates = Assembly.Load("Sims3GameplaySystems").GetType("Sims3.Gameplay.GameStates", true);
            var entered = EnteredWorld(gameStates);
            if (entered())
                throw new InvalidOperationException("The original game state was entered before the world was ready.");
            // Event 9 took the place of event 10 before the objects started.
            if (!scope.Activation.Notify(scope.Readiness, 0, true, count => { }, () =>
                {
                    NotifySavedWorld(world, 7);
                    CheckSavedActivationCallbacks(scope);
                    Stage("delivered original World.OnWorldLoadFinished");
                }))
                return false;
            return DispatchActivation(scope, entered, reached =>
            {
                if (!scope.Activation.ConfirmWithoutHousehold(reached))
                    return false;
                Volatile.Write(ref scope.Prepared, false);
                Stage("entered original InWorld state of a new game (household choice "
                    + StateCheck(gameStates, "IsPlayFlowState")() + ", town editor "
                    + StateCheck(gameStates, "IsEditTownState")() + ", live "
                    + StateCheck(gameStates, "IsLiveState")() + ")");
                StageHouseholds();
                DescribeTown(world, gameStates);
                return true;
            });
        }

        // The game's menu hands these details over with the world it starts. The save
        // dialog offers the name of the town out of them.
        private static void DescribeTown(Type world, Type gameStates)
        {
            const BindingFlags any = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
            try
            {
                FieldInfo field = gameStates.GetField("sWorldFileMetadata", any);
                object town = Activator.CreateInstance(field.FieldType);
                field.FieldType.GetField("mWorldFile", any).SetValue(town,
                    world.GetMethod("GetWorldFileName", any, null, Type.EmptyTypes, null).Invoke(null, null));
                object responder = gameStates.Assembly.GetType("Sims3.Gameplay.UI.Responder", true)
                    .GetProperty("Instance", any).GetValue(null, null);
                object menu = responder.GetType().GetProperty("MainMenuModel", any).GetValue(responder, null);
                var arguments = new[] { town };
                menu.GetType().GetMethod("GetWorldFileDetails", any).Invoke(menu, arguments);
                field.SetValue(null, arguments[0]);
            }
            catch (Exception error)
            {
                Stage("TOWN_DETAILS_FAIL the save dialog offers no name: " + error.GetBaseException().Message);
            }
        }

        /// How many households of the town have a house and live in it.
        private static void StageHouseholds()
        {
            const BindingFlags any = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
            Type type = Assembly.Load("Sims3GameplaySystems").GetType("Sims3.Gameplay.CAS.Household", true);
            var list = (System.Collections.IEnumerable)type.GetField("sHouseholdList", any).GetValue(null);
            int all = 0, homes = 0, living = 0;
            foreach (object family in list)
            {
                ++all;
                object home = type.GetProperty("LotHome", any).GetValue(family, null);
                object lives = home == null ? null : home.GetType().GetProperty("Household", any).GetValue(home, null);
                if (home != null) ++homes;
                if (home != null && ReferenceEquals(lives, family)) ++living;
            }
            Stage("households of the town (" + all + ", " + homes + " with a house, " + living + " living in it)");
        }

        // The start state is the choice of a household. The switch that turns it
        // off leads to the live mode or, without an active Sim, to the town editor.
        // A save goes to the live mode or, without an active Sim, to the town editor.
        private static Func<bool> EnteredWorld(Type gameStates)
        {
            var states = Array.ConvertAll(new[] { "IsPlayFlowState", "IsEditTownState", "IsLiveState" },
                name => StateCheck(gameStates, name));
            return () => Array.Exists(states, state => state());
        }

        private static Func<bool> StateCheck(Type gameStates, string name)
        {
            var property = gameStates.GetProperty(name, BindingFlags.Public | BindingFlags.Static);
            if (property == null || property.PropertyType != typeof(bool) || property.GetGetMethod() == null)
                throw new MissingMemberException(gameStates.FullName, name);
            return (Func<bool>)Delegate.CreateDelegate(typeof(Func<bool>), property.GetGetMethod());
        }
    }
}
