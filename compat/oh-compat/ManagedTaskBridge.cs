using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace OpenHood.Compat
{
    /// <summary>Runs managed actions on threads that cooperate with the native scheduler.</summary>
    public static class ManagedTaskBridge
    {
        private static readonly object dispatchSync = new object();
        private static readonly object traceSync = new object();
        private static readonly StringBuilder trace = new StringBuilder();
        private static readonly LegacyRegistration legacyRegistration = RegisterLegacy;
        private static readonly LegacyRemoval legacyRemoval = RemoveLegacy;
        private static readonly ResetRequest resetRequest = RequestReset;
        private static readonly LegacyLookup legacyLookup = FindLegacy;
        private static readonly Dictionary<ulong, LegacyTask> legacyTasks = new Dictionary<ulong, LegacyTask>();
        private static readonly Queue<ulong> pendingRemovals = new Queue<ulong>();
        private static readonly Queue<ulong> pendingIdleRemovals = new Queue<ulong>();
        private static readonly Dictionary<Thread, Removal> removals = new Dictionary<Thread, Removal>();
        private static readonly TickPublisher tickPublisher = PublishSimClockTick;
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int EnumQuery(IntPtr token, ulong value, IntPtr buffer, int capacity);
        private static readonly EnumQuery enumQuery = ResolveConstant;

        private static int ResolveConstant(IntPtr token, ulong value, IntPtr buffer, int capacity)
        {
            try
            {
                var type = OpaqueReferenceMarshaler.GetInstance(string.Empty).MarshalNativeToManaged(token) as Type;
                if (type == null)
                    return -1;
                string name = EnumSimpleHash.ConstantName(type, value);
                if (name == null)
                    return 0;
                byte[] bytes = Encoding.UTF8.GetBytes(name);
                if (bytes.Length <= capacity && buffer != IntPtr.Zero)
                    Marshal.Copy(bytes, 0, buffer, bytes.Length);
                return bytes.Length;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Cannot resolve enum field: " + error);
                return -1;
            }
        }

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int CommandDispatch(int op, uint key, IntPtr data, UIntPtr size);
        private static readonly CommandDispatch commandDispatch = DispatchCommand;
        private static readonly Dictionary<uint, Delegate> commands = new Dictionary<uint, Delegate>();

        private static int DispatchCommand(int op, uint key, IntPtr data, UIntPtr size)
        {
            try
            {
                Delegate handler;
                lock (commands)
                {
                    if (op == 1)
                    {
                        var input = OpaqueReferenceMarshaler.GetInstance(string.Empty);
                        commands[key] = (Delegate)input.MarshalNativeToManaged(data);
                        return 1;
                    }
                    if (op == 2)
                    {
                        commands.Remove(key);
                        return 1;
                    }
                    if (op != 3 || !commands.TryGetValue(key, out handler) || handler == null)
                        return 0;
                }
                byte[] bytes = new byte[checked((int)size.ToUInt64())];
                if (bytes.Length > 0)
                    Marshal.Copy(data, bytes, 0, bytes.Length);
                var args = new List<object>();
                using (var input = new System.IO.BinaryReader(new System.IO.MemoryStream(bytes, false)))
                {
                    while (input.BaseStream.Position < bytes.Length)
                    {
                        switch (input.ReadByte())
                        {
                            case 1: args.Add(input.ReadUInt64()); break;
                            case 2: args.Add(input.ReadInt64()); break;
                            case 3: args.Add(input.ReadSingle()); break;
                            case 4: args.Add(input.ReadInt32()); break;
                            case 5: args.Add(true); break;
                            case 6: args.Add(false); break;
                            case 7:
                                int length = input.ReadInt32();
                                if (length < 0 || length > (bytes.Length - input.BaseStream.Position) / 2)
                                    return -1;
                                var text = new char[length];
                                for (int n = 0; n < length; ++n)
                                    text[n] = (char)input.ReadUInt16();
                                args.Add(new string(text));
                                break;
                            default: return -1;
                        }
                    }
                }
                // The callback takes a single Object[] argument and can issue
                // further commands. The queue acceptance result is already final.
                handler.DynamicInvoke(new object[] { args.ToArray() });
                return 1;
            }
            catch (Exception error)
            {
                return CallbackStatus("command", 0, error, -1);
            }
        }

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ServiceInvoke(int kind, IntPtr token, uint a, uint b, long id, IntPtr text, int length);
        private static readonly ServiceInvoke serviceInvoke = InvokeService;
        private static readonly Delegate[] serviceDelegates = new Delegate[4];

        private static int InvokeService(int kind, IntPtr token, uint a, uint b, long id, IntPtr text, int length)
        {
            try
            {
                Delegate handler;
                lock (serviceDelegates)
                {
                    if (kind < 0)
                    {
                        var input = OpaqueReferenceMarshaler.GetInstance(string.Empty);
                        serviceDelegates[-kind - 1] = (Delegate)input.MarshalNativeToManaged(token);
                        return 1;
                    }
                    handler = serviceDelegates[kind - 1];
                }
                if (handler == null)
                    return 0;
                if (kind == 3)
                {
                    handler.DynamicInvoke(a, b, checked((uint)id));
                    return 1;
                }
                if (kind == 4)
                    return (bool)handler.DynamicInvoke(a, b, id) ? 1 : 0;
                string caption = length == 0 ? string.Empty : Marshal.PtrToStringUni(text, length);
                return (bool)handler.DynamicInvoke(caption) ? 1 : 0;
            }
            catch (Exception error)
            {
                return CallbackStatus("service " + kind, unchecked((ulong)id), error, -1);
            }
        }

        private static readonly HeapSize heapSize = () => GC.GetTotalMemory(false);
        private static readonly ClearReflection clearReflection = BootTrace.ClearReflectionCache;
        private static TickFields tickFields;
        private static Func<float?> sampleCalendar;
        private static Exception firstClockFailure;
        private static long nextManagedId = 1023;
        private static string firstFailure;
        private static volatile bool keepPlaying;
        [ThreadStatic] private static ulong restoringBeforeFirstPermit;

        internal static bool IsInitialRestore(ulong id)
        {
            return id != 0 && restoringBeforeFirstPermit == id;
        }

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int LegacyRegistration(IntPtr proxy, ulong id);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int LegacyRemoval(ulong id);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ResetRequest(ulong id, int status);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr LegacyLookup(ulong id);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int TickPublisher(ulong tick);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate long HeapSize();

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void ClearReflection();

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int YieldDispatch(ulong task, IntPtr filter, IntPtr method, IntPtr call);

        private static readonly YieldDispatch dispatchYield = ObserveYield;
        private static volatile YieldAnalysis analysis;
        [ThreadStatic] private static bool analyzing;

        private sealed class YieldAnalysis
        {
            internal Delegate Filter, Method, Call;
            private readonly Dictionary<ulong, bool> tasks = new Dictionary<ulong, bool>();
            private readonly Dictionary<RuntimeMethodHandle, int> methods = new Dictionary<RuntimeMethodHandle, int>();

            internal void Observe(ulong id)
            {
                if (Call == null)
                    return;
                bool include = true;
                if (Filter != null && !tasks.TryGetValue(id, out include))
                {
                    include = (bool)Filter.DynamicInvoke(id);
                    tasks[id] = include;
                }
                if (Method != null)
                {
                    // The saved task lists frames from the outermost managed
                    // entry towards the yield. Exclude scheduler infrastructure.
                    var stack = new StackTrace(false);
                    bool accepted = false;
                    for (int index = stack.FrameCount - 1; index >= 0; --index)
                    {
                        var item = stack.GetFrame(index).GetMethod();
                        if (item == null || item.DeclaringType == null)
                            continue;
                        var assembly = item.DeclaringType.Assembly;
                        if (assembly == typeof(ManagedTaskBridge).Assembly || assembly == typeof(object).Assembly)
                            continue;
                        RuntimeMethodHandle key = item.MethodHandle;
                        int mode;
                        if (!methods.TryGetValue(key, out mode))
                        {
                            mode = Convert.ToInt32(Method.DynamicInvoke(key), CultureInfo.InvariantCulture);
                            methods[key] = mode;
                        }
                        if (mode == 0 || mode == 1)
                        {
                            accepted = mode == 1;
                            break;
                        }
                    }
                    include &= accepted;
                }
                if (include && ReferenceEquals(this, analysis))
                    Call.DynamicInvoke(id);
            }
        }

        // Registration runs before the marshaler releases the argument
        // handles. Keep the delegates themselves until the next disable.
        private static int ObserveYield(ulong id, IntPtr task, IntPtr method, IntPtr call)
        {
            try
            {
                if (id == 0)
                {
                    var input = OpaqueReferenceMarshaler.GetInstance(string.Empty);
                    analysis = call == IntPtr.Zero ? null : new YieldAnalysis {
                        Filter = (Delegate)input.MarshalNativeToManaged(task),
                        Method = (Delegate)input.MarshalNativeToManaged(method),
                        Call = (Delegate)input.MarshalNativeToManaged(call)
                    };
                    return 1;
                }
                var active = analysis;
                if (active != null && !analyzing)
                {
                    analyzing = true;
                    try { active.Observe(id); }
                    finally { analyzing = false; }
                }
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Yield observer failed: " + error);
                return 0;
            }
        }

        /// <summary>Registers the managed callback used to accept locally loaded task proxies.</summary>
        public static bool EnableLegacyRegistration()
        {
            IntPtr callback = Marshal.GetFunctionPointerForDelegate(legacyRegistration);
            RequireSuccess(Native.SetLegacyRegistration(callback), "bind legacy registration");
            RequireSuccess(Native.SetLegacyRemoval(Marshal.GetFunctionPointerForDelegate(legacyRemoval)),
                "bind legacy removal");
            RequireSuccess(Native.SetLegacyLookup(Marshal.GetFunctionPointerForDelegate(legacyLookup)),
                "bind legacy lookup");
            RequireSuccess(Native.SetManagedObservers(Marshal.GetFunctionPointerForDelegate(heapSize),
                Marshal.GetFunctionPointerForDelegate(clearReflection)), "bind managed runtime observations");
            RequireSuccess(Native.SetYieldDispatch(Marshal.GetFunctionPointerForDelegate(dispatchYield)),
                "bind yield observer");
            RequireSuccess(TaskControlBridge.Register(), "bind task context operations");
            RequireSuccess(Native.SetResetRequest(Marshal.GetFunctionPointerForDelegate(resetRequest)),
                "bind object resets");
            RequireSuccess(Native.SetEnumQuery(Marshal.GetFunctionPointerForDelegate(enumQuery)),
                "bind enum field lookup");
            RequireSuccess(Native.SetCommandDispatch(Marshal.GetFunctionPointerForDelegate(commandDispatch)),
                "bind script commands");
            RequireSuccess(Native.SetServiceInvoke(Marshal.GetFunctionPointerForDelegate(serviceInvoke)),
                "bind service notifications");
            return true;
        }

        // Simulator.TicksElapsed and the gameplay calendar read distinct statics.
        // Publish both before the scheduler releases a worker.
        private sealed class TickFields
        {
            internal readonly FieldInfo Simulator;
            internal readonly FieldInfo Calendar;

            internal TickFields(Type simClockType, Type simulatorType)
            {
                Simulator = Bind(simulatorType);
                Calendar = Bind(simClockType);
            }

            private static FieldInfo Bind(Type owner)
            {
                const BindingFlags flags = BindingFlags.DeclaredOnly | BindingFlags.Static | BindingFlags.NonPublic;
                FieldInfo field = owner.GetField("sSimTickCnt", flags);
                if (field == null || field.FieldType != typeof(long) || field.IsInitOnly || field.IsLiteral)
                    throw new MissingFieldException(owner.FullName, "sSimTickCnt");
                // A type initializer must not run under the native scheduler lock.
                RuntimeHelpers.RunClassConstructor(owner.TypeHandle);
                return field;
            }
        }

        internal static void EnableSimClock(Type simClockType, Type simulatorType)
        {
            var fields = new TickFields(simClockType, simulatorType);
            var sample = BindCalendar(simClockType);
            IntPtr callback = Marshal.GetFunctionPointerForDelegate(tickPublisher);
            lock (dispatchSync)
            {
                if (tickFields != null)
                    throw new InvalidOperationException("The managed simulation clock is already bound.");
                Volatile.Write(ref tickFields, fields);
                try
                {
                    RequireSuccess(Native.SetTickPublisher(callback), "bind managed simulation clock");
                    Volatile.Write(ref sampleCalendar, sample);
                }
                catch
                {
                    Volatile.Write(ref tickFields, null);
                    throw;
                }
            }
        }

        private static int PublishSimClockTick(ulong tick)
        {
            try
            {
                TickFields fields = Volatile.Read(ref tickFields);
                object value = checked((long)tick);
                fields.Simulator.SetValue(null, value);
                fields.Calendar.SetValue(null, value);
                return 1;
            }
            catch (Exception error)
            {
                Interlocked.CompareExchange(ref firstClockFailure, error, null);
                return -1;
            }
        }

        private static Func<float?> BindCalendar(Type clock)
        {
            const BindingFlags flags = BindingFlags.DeclaredOnly | BindingFlags.Static;
            var property = clock.GetProperty("CurrentTicks", flags | BindingFlags.Public,
                null, typeof(long), Type.EmptyTypes, null);
            if (property == null || property.GetGetMethod(true) == null)
                throw new MissingMemberException(clock.FullName, "CurrentTicks");
            var ticks = (Func<long>)Delegate.CreateDelegate(typeof(Func<long>), property.GetGetMethod(true));
            var owner = clock.Assembly.GetType("Sims3.Gameplay.Utilities.SimClockUtils", true);
            var singleton = owner.GetField("sSingleton", flags | BindingFlags.NonPublic);
            if (singleton == null || singleton.FieldType != owner)
                throw new MissingFieldException(owner.FullName, "sSingleton");
            return () => singleton.GetValue(null) == null ? (float?)null : SecondsOfDay(ticks());
        }

        // The original world clock takes the signed day remainder before rounding to float.
        internal static float SecondsOfDay(long currentTicks)
        {
            return (currentTicks % 54000L) * 1.6f;
        }

        private static float? SampleWorldSeconds()
        {
            var sample = Volatile.Read(ref sampleCalendar);
            return sample == null ? null : sample();
        }

        internal static float WorldSecondsOfDay()
        {
            var seconds = SampleWorldSeconds();
            if (!seconds.HasValue)
                throw new InvalidOperationException("The managed calendar clock is unavailable.");
            return seconds.Value;
        }

        internal static void VerifySimClock()
        {
            TickFields fields = Volatile.Read(ref tickFields);
            long now = Now();
            if (fields == null || (long)fields.Simulator.GetValue(null) != now
                || (long)fields.Calendar.GetValue(null) != now)
                throw new InvalidOperationException("The managed simulation clock differs from the scheduler.");
        }

        /// <summary>Registers an action and starts a worker that waits for its first permit.</summary>
        public static void Start(ulong id, Action action)
        {
            StartParked(id, action);
        }

        internal static Thread StartParked(ulong id, Action action)
        {
            if (id == 0)
                throw new ArgumentOutOfRangeException("id");
            Thread worker;
            StartCore(id, action, null, out worker);
            return worker;
        }

        /// <summary>Starts the script of a saved object that has no stack to continue.</summary>
        internal static Thread StartSaved(ulong id, object proxy)
        {
            return StartParked(id, ProxyScript(id, proxy).Run);
        }

        internal static Thread StartCreated(ulong id, object proxy, int execution)
        {
            if (id == 0)
                throw new ArgumentOutOfRangeException("id");
            if (execution < 2 || execution > 4)
                throw new ArgumentOutOfRangeException("execution");
            Thread worker;
            StartCore(id, ProxyScript(id, proxy).Run, null, out worker, execution);
            return worker;
        }

        private static Script ProxyScript(ulong id, object proxy)
        {
            Type type = proxy.GetType();
            var execution = type.GetProperty("ExecuteType");
            var simulate = type.GetMethod("Simulate", Type.EmptyTypes);
            if (execution == null || simulate == null || simulate.ReturnType != typeof(void) || simulate.IsStatic)
                throw new InvalidOperationException("The object's simulation entry is unavailable.");
            return new Script
            {
                Id = id,
                Owner = proxy,
                Execution = Convert.ToInt32(execution.GetValue(proxy, null)),
                Simulate = (Action)Delegate.CreateDelegate(typeof(Action), proxy, simulate)
            };
        }

        /// <summary>Starts a managed action with an identifier allocated by this bridge.</summary>
        public static ulong StartManaged(Action action)
        {
            Thread worker;
            return StartCore(0, action, null, out worker);
        }

        private static ulong StartCore(ulong id, Action action, Action<ulong> assignId, out Thread worker,
            int createdExecution = 0, LegacyTask legacyTask = null)
        {
            if (action == null)
                throw new ArgumentNullException("action");

            lock (dispatchSync)
            {
                int status;
                bool allocateId = id == 0;
                do
                {
                    if (allocateId)
                        id = checked((ulong)++nextManagedId);
                    if (legacyTasks.ContainsKey(id))
                        status = 0;
                    // ExecuteType.None owns an immediately visible proxy but no worker.
                    else if (legacyTask != null && legacyTask.Simulate == null)
                    {
                        assignId(id);
                        legacyTasks.Add(id, legacyTask);
                        worker = null;
                        return id;
                    }
                    else
                        status = createdExecution != 0 ? Native.RegisterCreated(id, createdExecution)
                            : legacyTask != null && legacyTask.Execution == Script.Task ? Native.RegisterIdle(id) : Native.Register(id);
                } while (allocateId && status == 0);
                if (status == 0 && legacyTask != null)
                {
                    worker = null;
                    return 0;
                }
                RequireSuccess(status, "register");
                try
                {
                    if (assignId != null)
                        assignId(id);
                    if (legacyTask != null)
                        legacyTasks.Add(id, legacyTask);
                    worker = StartWorker(id, action);
                    if (legacyTask != null)
                        legacyTask.Worker = worker;
                    return id;
                }
                catch
                {
                    if (legacyTask != null)
                        legacyTasks.Remove(id);
                    Native.Abandon(id);
                    throw;
                }
            }
        }

        private static Thread StartWorker(ulong id, Action action, Script saved = null)
        {
            var worker = new Thread(() => Run(id, action, saved)) { IsBackground = true };
            worker.Start();
            return worker;
        }

        // The one call of a PostLoad or of a constructor while a world is loaded. The
        // original lets no script wait there. A native wait that comes to it anyway
        // ends the call, and the object loses its script.
        internal sealed class Initialization
        {
            internal volatile string WaitedAt;

            /// Whether this failure of the running call is a wait that nobody handled.
            internal static bool Waited(Exception error)
            {
                return initializing != null
                    && (initializing.WaitedAt != null || error.GetBaseException() is WaitRefused);
            }

            internal void Run(Action callback)
            {
                initializing = this;
                try { callback(); }
                catch (Exception error)
                {
                    // The dropped remainder has no failures of its own.
                    if (!Waited(error))
                        throw;
                    if (WaitedAt == null)
                        WaitedAt = error.ToString();
                }
                finally { initializing = null; }
            }
        }

        internal sealed class WaitRefused : Exception
        {
            internal WaitRefused() : base("Attempting to yield in a non-yielding context!") { }
        }

        /// <summary>
        /// The answer to a script that asks whether it may wait. True refuses, and
        /// with shouldThrow the refusal is an exception that the script can handle.
        /// </summary>
        public static bool RefusesWait(bool shouldThrow)
        {
            if (initializing == null && !creating && !TaskFrameCapture.RefusesWait())
                return false;
            if (shouldThrow)
                throw new WaitRefused();
            return true;
        }

        [ThreadStatic]
        private static Initialization initializing;
        [ThreadStatic]
        private static bool creating;

        /// The script of an object that another script creates. The original runs it inside the call and lets
        /// nothing wait there, although the creator itself may wait.
        internal static bool RunCreation(Func<bool> create)
        {
            bool outer = creating;
            creating = true;
            try { return create(); }
            finally { creating = outer; }
        }

        /// <summary>Runs a PostLoad on its own task. False when it waited and was cut there.</summary>
        internal static bool RunInitialization(ulong id, Action callback)
        {
            bool waited;
            int suspended = RunOnPermit(id, callback, out waited);
            if (!waited && suspended != 0)
                throw new InvalidOperationException("PostLoad did not complete on its initialization permit, status "
                    + suspended + ".");
            return !waited;
        }

        /// Runs a callback on one permit. A callback that suspends is ended, and the answer is false.
        internal static bool TryRunInitialization(ulong id, Action callback)
        {
            bool waited;
            return RunOnPermit(id, callback, out waited) == 0 && !waited;
        }

        private static int RunOnPermit(ulong id, Action callback, out bool waited)
        {
            lock (scripts)
                loadingReset = 0;
            var pass = new Initialization();
            var worker = new System.Threading.Tasks.Task(() => Run(id, () => pass.Run(callback)));
            lock (dispatchSync)
            {
                RequireSuccess(Native.RegisterInitialization(id), "grant initialization permit");
                try
                {
                    worker.Start(System.Threading.Tasks.TaskScheduler.Default);
                }
                catch
                {
                    Native.Abandon(id);
                    throw;
                }
            }
            int timeout = StartupTimeoutMillis();
            if (Native.WaitUntilIdle((uint)timeout) != 1)
                throw new TimeoutException("The PostLoad worker did not release its permit.");
            int suspended = Native.Cancel(id);
            if (!worker.Wait(timeout))
                throw new TimeoutException("The PostLoad worker did not finish after its permit ended.");
            CheckFailures();
            waited = pass.WaitedAt != null;
            if (waited)
                Console.Error.WriteLine("POSTLOAD_WAITED object=" + id.ToString("X16") + "\n" + pass.WaitedAt);
            return suspended;
        }

        internal static Thread RestoreBeforeFirstPermit(ulong id, object proxy, Func<bool> restore)
        {
            lock (dispatchSync)
            {
                if (id == 0 || restoringBeforeFirstPermit != 0)
                    throw new InvalidOperationException("Invalid initial task restore.");
                RequireSuccess(Native.RegisterWaiting(id), "reserve saved worker");
                restoringBeforeFirstPermit = id;
                try
                {
                    bool restored = restore();
                    if (restored != SavedTaskResume.IsScheduled(id))
                        throw new InvalidOperationException("Saved task registration differs from the restore result: "
                            + id.ToString("X16") + ".");
                    if (!restored)
                    {
                        // PendingAdds decides whether a proxy without a stack needs a worker.
                        RequireSuccess(Native.Abandon(id), "release rejected saved worker");
                        return null;
                    }
                    var script = ProxyScript(id, proxy);
                    script.Hold();
                    lock (scripts)
                    {
                        if (loadingReset == id)
                        {
                            loadingReset = 0;
                            script.ResetRequested = true;
                            script.ResetRequester = loadingRequester;
                            resetQueue.Add(id);
                        }
                    }
                    return StartWorker(id, () => script.RunFrom(() =>
                    {
                        if (!SavedTaskResume.RunCommitted(proxy))
                            throw new BridgeFailure("The saved worker lost its stack: " + id.ToString("X16") + ".");
                    }), script);
                }
                catch
                {
                    lock (scripts)
                        scripts.Remove(id);
                    SavedTaskResume.Discard(id);
                    Native.Abandon(id);
                    throw;
                }
                finally
                {
                    restoringBeforeFirstPermit = 0;
                }
            }
        }

        internal static void RetireParked(ulong id, Thread worker)
        {
            if (worker.IsAlive)
            {
                if (Native.Cancel(id) < 0 || !worker.Join(StartupTimeoutMillis()))
                    throw new InvalidOperationException("A saved worker could not be retired: " + id + ".");
            }
            lock (scripts)
                scripts.Remove(id);
            SavedTaskResume.Discard(id);
        }

        // Destruction interrupts a suspended script. Releasing an entire
        // saved world instead drops the workers without requesting a reset.
        private sealed class Removal
        {
            internal Exception Reset;
        }

        private static Removal CurrentRemoval()
        {
            Removal removal;
            lock (removals)
                return removals.TryGetValue(Thread.CurrentThread, out removal) ? removal : null;
        }

        private static bool IsRemovalReset(Exception error)
        {
            var removal = CurrentRemoval();
            return removal != null && ReferenceEquals(error, removal.Reset);
        }

        internal static bool RetireRemoved(ulong id, Thread worker)
        {
            var removal = new Removal();
            lock (removals)
                removals.Add(worker, removal);
            try
            {
                RetireParked(id, worker);
                return removal.Reset != null;
            }
            finally
            {
                lock (removals)
                    removals.Remove(worker);
            }
        }

        /// <summary>Delivers the removal reset at the interrupted simulator sleep.</summary>
        public static void InterruptRemovedSleep(RuntimeTypeHandle simulator)
        {
            var removal = CurrentRemoval();
            if (removal == null)
            {
                // Its permit does not come back, so the script must not run on.
                if (initializing != null)
                    throw new TaskCancelled();
                var script = Script.Current;
                if (script != null)
                    script.DeliverReset(simulator);
                return;
            }
            if (removal.Reset != null)
                return;
            removal.Reset = NewReset(simulator);
            throw removal.Reset;
        }

        private static Exception NewReset(RuntimeTypeHandle simulator)
        {
            var type = Type.GetTypeFromHandle(simulator).Assembly.GetType("Sims3.SimIFace.ResetException", true);
            return (Exception)Activator.CreateInstance(type);
        }

        // Objects with a stack, by ID. Only these can be reset. The original
        // keeps the request with the stack and drops both together.
        private static readonly Dictionary<ulong, Script> scripts = new Dictionary<ulong, Script>();
        // Requests in the order they came.
        private static readonly List<ulong> resetQueue = new List<ulong>();
        // An object that asked for itself in PostLoad, before its saved stack is restored.
        private static ulong loadingReset;
        private static string loadingRequester;
        private static volatile bool servingResets;

        /// <summary>The handler of a reset may remove its own object. Its worker cannot join itself.</summary>
        internal static bool ServingResets { get { return servingResets; } }

        private static int RequestReset(ulong id, int status)
        {
            try
            {
                if (status != 0 && status != 1)
                    return 0;
                lock (scripts)
                {
                    Script script;
                    if (!scripts.TryGetValue(id, out script))
                    {
                        if (CurrentTask() == id && Script.Current == null)
                        {
                            loadingReset = status == 1 ? id : 0;
                            loadingRequester = ScriptResets.Requester();
                        }
                        return 1;
                    }
                    if (status == 1 && !script.ResetRequested)
                        script.ResetRequester = ScriptResets.Requester();
                    script.ResetRequested = status == 1;
                    if (status == 0)
                        return 1;
                    if (!resetQueue.Contains(id))
                        resetQueue.Add(id);
                }
                // A sleeper that gets its turn before the next pass is reset there.
                if (Native.Wake(id, 0) < 0)
                    throw new BridgeFailure("Native task operation failed: wake for a reset");
                return 1;
            }
            catch (Exception error)
            {
                ReportFailure(id, error);
                return 1;
            }
        }

        /// <summary>
        /// A script on this thread called native code, which now calls a script
        /// function. No exception can cross the native frames between the two.
        /// </summary>
        internal static void EnterCallback()
        {
            if (Script.Current != null)
                ++Script.Current.Nested;
        }

        internal static void LeaveCallback()
        {
            if (Script.Current != null)
                --Script.Current.Nested;
        }

        // The original looks for requests before it runs any script of the
        // frame or tick. A wait on something other than sleep stays whole. Its
        // request is served at the next sleep.
        private static void ServeResets(int timeoutMillis)
        {
            var waiting = new List<ulong>();
            bool served = false;
            while (true)
            {
                Script script;
                lock (scripts)
                {
                    if (resetQueue.Count == 0)
                    {
                        resetQueue.AddRange(waiting);
                        break;
                    }
                    ulong id = resetQueue[0];
                    resetQueue.RemoveAt(0);
                    if (!scripts.TryGetValue(id, out script) || !script.ResetRequested)
                        continue;
                    // The script behind a sleeping callback goes on when the
                    // callback ends. It needs a permit for that, so the
                    // sleeper is woken and reset on its own turn.
                    bool nested = script.Nested != 0;
                    bool sleeps = Native.CanInterrupt(id) == 1;
                    if (nested && sleeps && Native.Wake(id, 0) < 0)
                        throw new BridgeFailure("Native task operation failed: wake a callback for a reset");
                    if (nested || !sleeps)
                    {
                        waiting.Add(id);
                        continue;
                    }
                    script.ResetRequested = false;
                }
                servingResets = true;
                try { script.Interrupt(timeoutMillis); }
                finally { servingResets = false; }
                served = true;
            }
            if (!served)
                return;
            CheckFailures();
            BootTrace.RetireDestroyedWorkers();
            RetireLegacyTasks(false);
        }

        /// <summary>Dispatches tasks up to an absolute game tick with bounded worker waits.</summary>
        public static int AdvanceTo(long through)
        {
            int count = Advance("live", through, int.MaxValue, TaskPassBudget.LivePassMillis(), TaskPassBudget.HangMillis(), null);
            string progress = SavedTaskResume.CheckThrough(through);
            if (progress != null)
                BootTrace.Stage(progress);
            return count;
        }

        /// <summary>Summarizes the durations of the dispatch passes so far.</summary>
        public static string PassProfile()
        {
            return TaskPassProfile.Shared.Summary();
        }

        /// <summary>Budget for world load, initialization and activation passes.</summary>
        internal static int StartupTimeoutMillis()
        {
            return TaskPassBudget.LoadPassMillis();
        }

        /// <summary>Runs a load pass with at most <paramref name="dispatchLimit"/> permits.</summary>
        internal static int AdvanceAtMost(long through, int dispatchLimit, int timeoutMillis)
        {
            return Advance("load", through, dispatchLimit, timeoutMillis, timeoutMillis, null);
        }

        internal static int AdvanceSavedActivation(long through, int dispatchLimit, int timeoutMillis, Func<bool> enteredLiveState)
        {
            if (enteredLiveState == null)
                throw new ArgumentNullException("enteredLiveState");
            if (!BootTrace.HasPendingSavedActivation())
                throw new InvalidOperationException("The saved scene is not awaiting activation.");
            return Advance("activation", through, dispatchLimit, timeoutMillis, timeoutMillis, enteredLiveState);
        }

        private static int Advance(string kind, long through, int dispatchLimit, int timeoutMillis, int hangMillis,
            Func<bool> enteredLiveState)
        {
            if (through < 0)
                throw new ArgumentOutOfRangeException("through");
            if (enteredLiveState == null && BootTrace.HasPreparedSave())
                throw new InvalidOperationException("The prepared saved world has not reached scene readiness.");

            BootTrace.RetireDestroyedWorkers();
            RetireLegacyTasks(true);
            ServeResets(timeoutMillis);
            RequireSuccess(Native.BeginPass(), "begin dispatch pass");
            var timer = Stopwatch.StartNew();
            int count = 0;
            try
            {
                int done = DispatchPass(through, dispatchLimit, timeoutMillis, hangMillis, enteredLiveState, timer, ref count);
                FinalizerGate.Drain(FinalizerFailed);
                return done;
            }
            finally
            {
                TaskPassProfile.Shared.Record(kind, through, count, timer.ElapsedMilliseconds);
            }
        }

        // The original drops an error of a finalizer and goes on. A failure of the bridge ends the next pass.
        private static void FinalizerFailed(object owner, Exception error)
        {
            if (EndsSession(error))
                ReportFailure(0, error);
            else
                ScriptFailures.Record(owner, 0, Now(), error);
        }

        // A worker of a load or activation pass may wait long for the world, so
        // there the pass budget is the hang limit too. Live passes have a short
        // one to report a deadlock without waiting for the budget.
        private static int DispatchPass(long through, int dispatchLimit, int timeoutMillis, int hang,
            Func<bool> enteredLiveState, Stopwatch timer, ref int count)
        {
            long excused = 0;
            while (count < dispatchLimit && (enteredLiveState == null || !enteredLiveState()))
            {
                CheckFailures();
                if (timer.ElapsedMilliseconds - excused >= timeoutMillis)
                    throw new TimeoutException("Managed schedule did not reach tick " + through
                        + " within its " + timeoutMillis + " ms pass budget.");

                ulong id;
                lock (dispatchSync)
                    id = Native.Dispatch((ulong)through);
                if (id == 0)
                    return count;
                if (id == ulong.MaxValue)
                {
                    CheckFailures();
                    throw new InvalidOperationException("Native scheduler rejected dispatch.");
                }

                long began = timer.ElapsedMilliseconds;
                int idle = TaskPassBudget.AwaitWorker(hang, Native.WaitUntilIdle, () => Native.WorkerTime(id),
                    () => timer.ElapsedMilliseconds,
                    millis => BootTrace.Stage("Managed task " + id + " has been at work for " + millis + " ms"));
                if (idle == 0)
                    throw new TimeoutException("Managed task " + id + " neither worked nor released its permit for "
                        + hang + " ms (hang limit).");
                RequireSuccess(idle, "wait for worker");
                excused += Math.Max(0, timer.ElapsedMilliseconds - began - TaskPassBudget.TurnChargeMillis);
                BootTrace.RetireDestroyedWorkers();
                // A threaded task's timer can expire later in this very pass.
                RetireLegacyTasks(false);
                count = checked(count + 1);
            }
            CheckFailures();
            return count;
        }

        /// <summary>Returns the current scheduler tick.</summary>
        public static long Now()
        {
            return checked((long)Native.Now());
        }

        /// <summary>Returns the calling worker's task ID, or zero outside a task.</summary>
        public static ulong CurrentTask()
        {
            return Native.Current();
        }

        /// <summary>Suspends the calling worker until the scheduler reissues its permit.</summary>
        public static void Sleep(uint ticks)
        {
            if (CurrentTask() == 0)
                throw new InvalidOperationException("Sleep requires a running managed task.");
            int status = Native.Sleep(ticks);
            if (status == 0 && CurrentTask() == 0)
                throw new TaskCancelled();
            RequireSuccess(status, "sleep");
        }

        /// <summary>Reports the original task's frame result after its selected lot has rendered.</summary>
        public static void WaitForFrameEvaluation(Delegate callback)
        {
            WaitForSelectedFrame(callback, BootTrace.SavedHouseholdLot());
        }

        private static void WaitForSelectedFrame(Delegate callback, ulong lotId)
        {
            ulong id = CurrentTask();
            var seconds = SampleWorldSeconds();
            int result = TaskControlBridge.Wait(callback, "GameUtils_WaitForFrameEvaluation", () => seconds.HasValue
                ? Native.WaitTimedSavedFrame(lotId, seconds.Value) : Native.WaitSavedFrame(lotId));
            if (result == -1)
                throw new TaskCancelled();
            if (result < 0)
                throw new BridgeFailure("The registered renderer did not complete the saved-lot frame.");
            callback.DynamicInvoke(id, result == 1, 4, false);
        }

        /// <summary>Delivers the lot monitor's Boolean to the original waiting task.</summary>
        public static void WaitForDetailedLots(Delegate callback, ulong lotId, uint flags)
        {
            ulong id = CurrentTask();
            int result = TaskControlBridge.Wait(callback, "World_WaitForDetailedLots", () => Native.WaitDetailedLots(lotId, flags));
            if (result == -1)
                throw new TaskCancelled();
            if (result == -3)
                throw new BridgeFailure("Unverified detailed-lot state for lot "
                    + lotId.ToString("X16") + ", flags " + flags.ToString("X8") + ".");
            if (result < 0)
                throw new BridgeFailure("The world cannot evaluate the requested detailed lots.");
            callback.DynamicInvoke(id, result == 1, 4, false);
        }

        /// <summary>Delivers scene readiness for the masked objects to the original waiting task.</summary>
        public static void WaitForSceneReadiness(uint mask, Delegate callback)
        {
            ulong id = CurrentTask();
            // TS3W waits for scene nodes of the masked types whose model is still building.
            // The native side polls the assembly of the saved Sim models on every pass.
            int result = TaskControlBridge.Wait(callback, "GameUtils_WaitForSceneReadiness", () => Native.WaitSceneReadiness(mask));
            if (result == -1)
                throw new TaskCancelled();
            if (result != 1)
                throw new BridgeFailure("The world cannot evaluate scene readiness.");
            callback.DynamicInvoke(id, true, 4, false);
        }

        /// <summary>Queues a suspended worker at the current tick.</summary>
        public static bool Wake(ulong id)
        {
            int status = Native.Wake(id, 0);
            if (status == 0)
                return false;
            RequireSuccess(status, "wake");
            return true;
        }

        /// <summary>Appends a single probe event with its scheduler tick and task.</summary>
        public static void Record(string action)
        {
            if (action == null || action.Contains("\t") || action.Contains("\r") || action.Contains("\n"))
                throw new ArgumentException("A probe event must fit in one TSV field.", "action");
            ulong tick = Native.Now();
            ulong id = CurrentTask();
            lock (traceSync)
                Append(tick.ToString(CultureInfo.InvariantCulture), id, action);
        }

        /// <summary>Returns the probe log as UTF-8 TSV rows of tick, task ID, and event.</summary>
        public static byte[] Snapshot()
        {
            lock (traceSync)
                return Encoding.UTF8.GetBytes(trace.ToString());
        }

        /// <summary>Queues three controlled actions that test ties, explicit wake, and stack retention.</summary>
        public static bool StartSynthetic()
        {
            Start(1024, () =>
            {
                ulong identity = CurrentTask();
                Record("start");
                Sleep(4);
                Record("wake");
                Sleep(0);
                if (identity != CurrentTask())
                    throw new InvalidOperationException("Task identity changed during suspension.");
                Record("finish");
            });
            Start(2, () =>
            {
                Record("start");
                Sleep(2);
                Record("wake");
                if (!Wake(1024))
                    throw new InvalidOperationException("Expected an earlier task to be suspended.");
                Sleep(2);
                Record("finish");
            });
            StartManaged(() =>
            {
                Record("start");
                Sleep(2);
                Record("finish");
            });
            return true;
        }

        // Runs an object's script. The original leaves an object of the modes
        // Threaded and Task in the table that it walks, whether Simulate
        // returned, was reset or threw. An object without a stack starts anew
        // when its turn comes: Task on the next pass, Threaded on the next tick.
        private class Script
        {
            internal const int Threaded = 3;
            internal const int Task = 4;

            [ThreadStatic] private static Script current;

            internal ulong Id;
            internal object Owner;
            internal Action Simulate;
            internal int Execution;
            internal volatile bool InCall;
            // Script functions below native calls of this script. Written by its worker only.
            internal volatile int Nested;
            // Guarded by the script table.
            internal bool ResetRequested;
            // The method that asked, for the trace.
            internal string ResetRequester;
            private volatile Interruption interruption;
            private Exception delivered;

            internal static Script Current { get { return current; } }

            private sealed class Interruption
            {
                internal readonly ManualResetEvent Left = new ManualResetEvent(false);
                internal readonly ManualResetEvent Continue = new ManualResetEvent(false);
                internal volatile bool Ended;
                internal bool Delivered;

                internal void Leave(bool ended)
                {
                    Ended = ended;
                    Left.Set();
                }
            }

            internal void Run()
            {
                RunFrom(Simulate);
            }

            // A restored stack is the first call, and only once.
            internal void RunFrom(Action call)
            {
                // A standalone task learns its ID when it is registered.
                if (Id == 0)
                    Id = CurrentTask();
                current = this;
                try
                {
                    while (true)
                    {
                        Hold();
                        long started = Now();
                        InCall = true;
                        string end;
                        try { end = Call(call); }
                        finally
                        {
                            InCall = false;
                            Release();
                        }
                        bool polled = end == "returned" && Now() == started;
                        if (interruption != null ? !Reenter() : Execution < Threaded || !WaitForTurn())
                            return;
                        // Standalone Task objects are polls that return every time.
                        if (Execution == Threaded || end != "returned")
                            ScriptRestarts.Record(Owner, Id, Now(), end, polled);
                        call = Simulate;
                    }
                }
                finally
                {
                    current = null;
                    var pass = interruption;
                    if (pass != null)
                        pass.Leave(true);
                }
            }

            // A removed object gets one call without a permit and no new start.
            internal void RunRemoved(Action call)
            {
                current = this;
                try { Call(call); }
                finally { current = null; }
            }

            private string Call(Action call)
            {
                delivered = null;
                var pending = TaskFrameCapture.Depth();
                try
                {
                    call();
                }
                catch (Exception error)
                {
                    var pass = interruption;
                    var removal = CurrentRemoval();
                    bool withoutTask = pass != null && pass.Delivered || removal != null && removal.Reset != null;
                    bool cut = pass != null && error is TaskCancelled
                        || withoutTask && ScriptFailures.NoteResetYield(Owner, error);
                    if (!cut && !(delivered != null && ReferenceEquals(error, delivered)))
                    {
                        if (error is TaskCancelled || IsRemovalReset(error)
                            || EndsSession(error))
                            throw;
                        ScriptFailures.Record(Owner, Id, Now(), error);
                        // Resets also run while a save loads. The original only
                        // prints what leaves their handler, so loading goes on.
                        if (!keepPlaying && delivered == null)
                            throw;
                        return "failed with " + error.GetBaseException().GetType().FullName;
                    }
                }
                finally { TaskFrameCapture.Unwind(pending); }
                return delivered == null ? "returned" : "was reset";
            }

            // A callback ended with the reset of its script. The request is
            // made again, so that the script behind it is reset as well. It is
            // served like one that a script makes for itself.
            internal void RepeatReset(Exception error)
            {
                if (delivered == null || !ReferenceEquals(error, delivered))
                    return;
                lock (scripts)
                {
                    ResetRequested = true;
                    if (!resetQueue.Contains(Id))
                        resetQueue.Add(Id);
                }
            }

            // The object has a stack from here on, so that it can be reset.
            internal void Hold()
            {
                lock (scripts)
                    scripts[Id] = this;
            }

            // A request still open belongs to the stack that has just ended.
            private void Release()
            {
                lock (scripts)
                {
                    scripts.Remove(Id);
                    ResetRequested = false;
                }
            }

            // Runs at the sleep that a reset interrupts.
            internal void DeliverReset(RuntimeTypeHandle simulator)
            {
                var pass = interruption;
                if (pass == null)
                {
                    lock (scripts)
                    {
                        if (!ResetRequested)
                            return;
                        ResetRequested = false;
                    }
                }
                else if (pass.Delivered)
                    // The pass gives the stack one run. The original drops
                    // whatever is left when the handler waits.
                    throw new TaskCancelled();
                else
                    pass.Delivered = true;
                delivered = NewReset(simulator);
                ScriptResets.Record(Owner, Id, Now(), pass != null ? "in the reset pass"
                    : Nested != 0 ? "inside a callback" : "on its turn",
                    ResetRequester);
                throw delivered;
            }

            // Called by the dispatcher between two permits. The worker unwinds
            // without a permit, so the handler sees no current task.
            internal void Interrupt(int timeoutMillis)
            {
                var pass = new Interruption();
                interruption = pass;
                if (Native.Cancel(Id) != 1)
                    throw new BridgeFailure("The object could not be interrupted: " + Id.ToString("X16") + ".");
                if (!pass.Left.WaitOne(timeoutMillis))
                    throw new TimeoutException("The reset of object " + Id.ToString("X16") + " did not finish within "
                        + timeoutMillis + " ms.");
                if (pass.Ended)
                    return;
                RequireSuccess(Execution == Task ? Native.RegisterIdle(Id) : Native.Register(Id), "register after a reset");
                pass.Continue.Set();
            }

            // Gives the unwound stack back and waits for the first permit of the next one.
            private bool Reenter()
            {
                var pass = interruption;
                SavedTaskResume.Discard(Id);
                if (Native.Finish() < 0)
                    throw new BridgeFailure("Native task operation failed: finish after a reset");
                bool ends = Execution < Threaded;
                interruption = null;
                pass.Leave(ends);
                if (ends)
                    return false;
                pass.Continue.WaitOne();
                int status = Native.Enter(Id);
                if (status == 0)
                    return false;
                RequireSuccess(status, "enter after a reset");
                return true;
            }

            // The permit of a saved stack was withdrawn before its first run.
            internal bool InterruptedBeforeEntry
            {
                get { return interruption != null; }
            }

            // False when the object was removed in the meantime.
            private bool WaitForTurn()
            {
                long next = Now() + 1;
                while (true)
                {
                    int result = Execution == Task ? Native.YieldPass() : Native.Sleep(1);
                    if (result == 0)
                        return false;
                    RequireSuccess(result, "wait for the next start");
                    // An explicit wake does not bring the next start forward.
                    if (Execution == Task || Now() >= next)
                        return true;
                }
            }
        }

        // All executable ITask instances can be removed during a sleep.
        private sealed class LegacyTask : Script
        {
            internal Action Stop;
            internal IDisposable Target;
            internal Thread Worker;
            internal bool Removing;
        }

        private static IntPtr FindLegacy(ulong id)
        {
            try
            {
                lock (dispatchSync)
                {
                    LegacyTask task;
                    return legacyTasks.TryGetValue(id, out task)
                        ? OpaqueReferenceMarshaler.TransferResult(task.Target) : IntPtr.Zero;
                }
            }
            catch (Exception error)
            {
                ReportFailure(id, error);
                return IntPtr.Zero;
            }
        }

        private static int RemoveLegacy(ulong id)
        {
            try
            {
                lock (dispatchSync)
                {
                    LegacyTask task;
                    if (!legacyTasks.TryGetValue(id, out task))
                        return 0;
                    if (!task.Removing)
                    {
                        (task.Execution == Script.Task ? pendingIdleRemovals : pendingRemovals).Enqueue(id);
                        task.Removing = true;
                    }
                    return 1;
                }
            }
            catch (Exception error)
            {
                ReportFailure(id, error);
                return -1;
            }
        }

        // A task can request its own destruction. Wait until no worker holds a
        // permit, and never hold dispatchSync while the task unwinds or disposes.
        /// <summary>
        /// Runs an object's own Stop or Dispose. The original notes an error there and goes on.
        /// </summary>
        internal static void RunCleanup(object owner, ulong id, Action call)
        {
            try { call(); }
            catch (Exception error)
            {
                if (EndsSession(error))
                    throw;
                ScriptFailures.Record(owner, id, Now(), error);
                if (!keepPlaying)
                    throw;
            }
        }

        private static void RetireLegacyTasks(bool beginPass)
        {
            while (true)
            {
                ulong id;
                LegacyTask task;
                lock (dispatchSync)
                {
                    if (pendingRemovals.Count != 0)
                        id = pendingRemovals.Dequeue();
                    else if (beginPass && pendingIdleRemovals.Count != 0)
                        id = pendingIdleRemovals.Dequeue();
                    else
                        return;
                    task = legacyTasks[id];
                }
                bool inCall = task.InCall;
                bool reset = task.Worker != null && RetireRemoved(id, task.Worker);
                try
                {
                    if (inCall && !reset)
                        RunCleanup(task.Owner, id, task.Stop);
                }
                finally
                {
                    try { RunCleanup(task.Owner, id, task.Target.Dispose); }
                    finally
                    {
                        lock (dispatchSync)
                            legacyTasks.Remove(id);
                    }
                }
            }
        }

        private static int RegisterLegacy(IntPtr proxy, ulong id)
        {
            try
            {
                if (proxy == IntPtr.Zero)
                    throw new ArgumentException("Expected an IUnknown task proxy.", "proxy");

                // The caller owns the incoming IUnknown. The registry holds the managed target.
                object task = Marshal.GetObjectForIUnknown(proxy);
                foreach (Type contract in task.GetType().GetInterfaces())
                {
                    if (contract.FullName != "Sims3.SimIFace.ITask")
                        continue;

                    MethodInfo simulate = contract.GetMethod("Simulate", Type.EmptyTypes);
                    if (simulate == null || simulate.ReturnType != typeof(void))
                        break;

                    int execution = Convert.ToInt32(contract.GetProperty("ExecuteType").GetValue(task, null));
                    if (execution < 1 || execution > 4)
                        throw new InvalidOperationException("Invalid ITask execution mode.");
                    var legacyTask = new LegacyTask { Owner = task, Execution = execution, Target = (IDisposable)task };
                    if (execution != 1)
                    {
                        legacyTask.Simulate = (Action)Delegate.CreateDelegate(typeof(Action), task, simulate);
                        legacyTask.Stop = (Action)Delegate.CreateDelegate(typeof(Action), task,
                            contract.GetMethod("Stop", Type.EmptyTypes));
                    }

                    PropertyInfo objectId = contract.GetProperty("ObjectId");
                    if (objectId == null || !objectId.CanRead || !objectId.CanWrite)
                        throw new InvalidOperationException("ITask.ObjectId cannot be assigned.");
                    object previous = objectId.GetValue(task, null);
                    try
                    {
                        Thread worker;
                        ulong registered = StartCore(id, legacyTask.Run, assigned =>
                        {
                            object guid = Activator.CreateInstance(objectId.PropertyType, new object[] { assigned });
                            objectId.SetValue(task, guid, null);
                        }, out worker, legacyTask: legacyTask);
                        return registered == 0 ? 0 : 1;
                    }
                    catch
                    {
                        objectId.SetValue(task, previous, null);
                        throw;
                    }
                }
                throw new InvalidOperationException("Task proxy did not expose ITask.Simulate().");
            }
            catch (Exception error)
            {
                ReportFailure(id, error);
                return -1;
            }
        }

        private static void Run(ulong id, Action action, Script saved = null)
        {
            bool entered = false;
            try
            {
                int status = Native.Enter(id);
                if (status == 0)
                {
                    if (CurrentRemoval() != null)
                    {
                        Action interrupt = () => SavedTaskResume.InterruptBeforeEntry(id, false);
                        var script = saved ?? action.Target as Script;
                        if (script == null)
                            interrupt();
                        else
                            script.RunRemoved(interrupt);
                    }
                    else if (saved != null && saved.InterruptedBeforeEntry)
                    {
                        entered = true;
                        saved.RunFrom(() => SavedTaskResume.InterruptBeforeEntry(id, true));
                    }
                    return;
                }
                RequireSuccess(status, "enter");
                entered = true;
                action();
            }
            catch (TaskCancelled)
            {
                // A cancelled waiter has no permit and cannot continue the action.
            }
            catch (Exception error)
            {
                // Only the exact exception supplied to the interpreter for
                // this removal may escape the root without a script failure.
                if (!IsRemovalReset(error))
                    ReportFailure(id, error);
            }
            finally
            {
                if (entered)
                {
                    try
                    {
                        SavedTaskResume.Discard(id);
                        int status = Native.Finish();
                        if (status != 0)
                            RequireSuccess(status, "finish");
                    }
                    catch (Exception error)
                    {
                        ReportFailure(id, error);
                    }
                }
            }
        }

        private static void RequireSuccess(int status, string operation)
        {
            if (status != 1)
                throw new BridgeFailure("Native task operation failed: " + operation);
        }

        /// <summary>
        /// Lets the session go on when an object's script fails, as the original does.
        /// Startup and offline checks stay strict. A failure of the bridge is always fatal.
        /// </summary>
        internal static void KeepPlaying(bool keep)
        {
            // What failed while the save was loading is not part of the session.
            if (keep)
                ScriptFailures.StartSession();
            keepPlaying = keep;
        }

        // An error of the host, even when it surfaces inside a script.
        private sealed class BridgeFailure : InvalidOperationException
        {
            internal BridgeFailure(string message) : base(message) { }
        }

        // Everything else that leaves a script is the script's own error.
        private static bool EndsSession(Exception error)
        {
            Exception cause = error.GetBaseException();
            return cause is BridgeFailure || cause is OutOfMemoryException;
        }

        /// <summary>
        /// Notes an error in a script function that native code called. No
        /// exception may cross the native caller, so the game plays on.
        /// </summary>
        internal static void CallbackFailed(string callback, ulong id, Exception error)
        {
            Exception cause = error.GetBaseException();
            if (EndsSession(error))
                ReportFailure(id, error);
            else if (cause is TaskCancelled || IsRemovalReset(cause)
                || cause.GetType().FullName == "Sims3.SimIFace.ResetException")
            {
                Console.Error.WriteLine("The task of callback " + callback + " ended inside it, object "
                    + id.ToString("X16"));
                if (Script.Current != null)
                    Script.Current.RepeatReset(cause);
            }
            else
                ScriptFailures.RecordAs("callback " + callback, id, Now(), error);
        }

        // Answer of a callback that ran and whose script threw.
        internal const int ScriptFault = -2;

        /// <summary>
        /// The answer to native code after an error in a callback. Reflection
        /// wraps what the script threw. That is the script's own failure and is
        /// counted here, so native code goes on. Any other error means that the
        /// callback never ran. The caller answers <paramref name="undelivered"/>,
        /// which native code records as an unsupported call.
        /// </summary>
        internal static int CallbackStatus(string callback, ulong id, Exception error, int undelivered)
        {
            if (error is TargetInvocationException)
            {
                CallbackFailed(callback, id, error);
                return ScriptFault;
            }
            Console.Error.WriteLine("CALLBACK_NOT_DELIVERED " + callback + " object " + id.ToString("X16") + ": " + error);
            return undelivered;
        }

        internal static void CheckFailures()
        {
            Exception clockError = Volatile.Read(ref firstClockFailure);
            if (clockError != null)
                throw new InvalidOperationException("Could not update the managed simulation clock.", clockError);
            lock (traceSync)
            {
                if (firstFailure != null)
                    throw new InvalidOperationException(firstFailure);
            }
        }

        private static void ReportFailure(ulong id, Exception error)
        {
            Exception cause = error.GetBaseException();
            string kind = cause.GetType().FullName;
            string stack = cause.StackTrace ?? string.Empty;
            if (stack.Length > 2048)
                stack = stack.Substring(0, 2048) + "\n...";
            lock (traceSync)
            {
                if (firstFailure == null)
                    firstFailure = "Managed task " + id.ToString(CultureInfo.InvariantCulture) + " failed: "
                        + kind + ": " + cause.Message + "\n" + stack;
                Append("-", id, "error:" + kind);
            }
        }

        private static void Append(string tick, ulong id, string action)
        {
            trace.Append(tick).Append('\t').Append(id.ToString(CultureInfo.InvariantCulture))
                .Append('\t').Append(action).Append('\n');
        }

        private sealed class TaskCancelled : Exception
        {
            internal TaskCancelled()
            {
                // The script may catch the exception itself.
                if (initializing != null && initializing.WaitedAt == null)
                    initializing.WaitedAt = Environment.StackTrace;
            }
        }

        private static class Native
        {
            private const string Module = "OpenHoodTaskBridge";

            [DllImport(Module, EntryPoint = "oh_task_set_yield_dispatch", ExactSpelling = true)]
            internal static extern int SetYieldDispatch(IntPtr callback);

            [DllImport(Module, EntryPoint = "oh_enum_set_query", ExactSpelling = true)]
            internal static extern int SetEnumQuery(IntPtr callback);

            [DllImport(Module, EntryPoint = "oh_command_set_dispatch", ExactSpelling = true)]
            internal static extern int SetCommandDispatch(IntPtr callback);

            [DllImport(Module, EntryPoint = "oh_service_set_invoke_v1", ExactSpelling = true)]
            internal static extern int SetServiceInvoke(IntPtr callback);

            [DllImport(Module, EntryPoint = "oh_task_register", ExactSpelling = true)]
            internal static extern int Register(ulong id);

            [DllImport(Module, EntryPoint = "oh_task_register_idle", ExactSpelling = true)]
            internal static extern int RegisterIdle(ulong id);

            [DllImport(Module, EntryPoint = "oh_task_register_created", ExactSpelling = true)]
            internal static extern int RegisterCreated(ulong id, int execution);

            [DllImport(Module, EntryPoint = "oh_task_register_waiting", ExactSpelling = true)]
            internal static extern int RegisterWaiting(ulong id);

            [DllImport(Module, EntryPoint = "oh_task_register_initialization", ExactSpelling = true)]
            internal static extern int RegisterInitialization(ulong id);

            [DllImport(Module, EntryPoint = "oh_task_cancel", ExactSpelling = true)]
            internal static extern int Cancel(ulong id);

            [DllImport(Module, EntryPoint = "oh_task_enter", ExactSpelling = true)]
            internal static extern int Enter(ulong id);

            [DllImport(Module, EntryPoint = "oh_task_dispatch", ExactSpelling = true)]
            internal static extern ulong Dispatch(ulong through);

            [DllImport(Module, EntryPoint = "oh_task_begin_pass", ExactSpelling = true)]
            internal static extern int BeginPass();

            [DllImport(Module, EntryPoint = "oh_task_wait_idle", ExactSpelling = true)]
            internal static extern int WaitUntilIdle(uint timeoutMillis);

            [DllImport(Module, EntryPoint = "oh_task_worker_time", ExactSpelling = true)]
            internal static extern long WorkerTime(ulong id);

            [DllImport(Module, EntryPoint = "oh_task_now", ExactSpelling = true)]
            internal static extern ulong Now();

            [DllImport(Module, EntryPoint = "oh_task_abandon", ExactSpelling = true)]
            internal static extern int Abandon(ulong id);

            [DllImport(Module, EntryPoint = "oh_task_set_legacy_registration", ExactSpelling = true)]
            internal static extern int SetLegacyRegistration(IntPtr callback);

            [DllImport(Module, EntryPoint = "oh_task_set_legacy_removal", ExactSpelling = true)]
            internal static extern int SetLegacyRemoval(IntPtr callback);

            [DllImport(Module, EntryPoint = "oh_task_set_legacy_lookup", ExactSpelling = true)]
            internal static extern int SetLegacyLookup(IntPtr callback);

            [DllImport(Module, EntryPoint = "oh_task_set_managed_observers", ExactSpelling = true)]
            internal static extern int SetManagedObservers(IntPtr size, IntPtr clear);

            [DllImport(Module, EntryPoint = "oh_task_set_tick_publisher", ExactSpelling = true)]
            internal static extern int SetTickPublisher(IntPtr callback);

            [DllImport(Module, EntryPoint = "oh_task_set_reset_request", ExactSpelling = true)]
            internal static extern int SetResetRequest(IntPtr callback);

            [DllImport(Module, EntryPoint = "oh_task_can_interrupt", ExactSpelling = true)]
            internal static extern int CanInterrupt(ulong id);

            [DllImport(Module, EntryPoint = "oh_task_finish", ExactSpelling = true)]
            internal static extern int Finish();

            [DllImport(Module, EntryPoint = "oh_task_sleep", ExactSpelling = true)]
            internal static extern sbyte Sleep(uint ticks);

            [DllImport(Module, EntryPoint = "oh_task_yield_pass", ExactSpelling = true)]
            internal static extern sbyte YieldPass();

            [DllImport(Module, EntryPoint = "oh_task_wait_saved_frame", ExactSpelling = true)]
            internal static extern sbyte WaitSavedFrame(ulong lotId);

            [DllImport(Module, EntryPoint = "oh_task_wait_timed_saved_frame", ExactSpelling = true)]
            internal static extern sbyte WaitTimedSavedFrame(ulong lotId, float worldSeconds);

            [DllImport(Module, EntryPoint = "oh_task_wait_scene_readiness", ExactSpelling = true)]
            internal static extern sbyte WaitSceneReadiness(uint mask);

            [DllImport(Module, EntryPoint = "oh_task_wait_detailed_lots", ExactSpelling = true)]
            internal static extern sbyte WaitDetailedLots(ulong lotId, uint flags);
            [DllImport(Module, EntryPoint = "oh_task_wake", ExactSpelling = true)]
            internal static extern sbyte Wake(ulong id, sbyte assertIfNotSleeping);

            [DllImport(Module, EntryPoint = "oh_task_current", ExactSpelling = true)]
            internal static extern ulong Current();
        }
    }
}
