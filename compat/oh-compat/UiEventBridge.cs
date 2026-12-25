using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Forwards native window events to the script's UI event entry point.</summary>
    internal static class UiEventBridge
    {
        private const string UiManagerType = "Sims3.UI.UIManager";
        private const string EntryPoint = "ProcessEventCallback";
        private static readonly UiEventSink sink = Dispatch;
        private static readonly UiTextEventSink textSink = DispatchText;
        private static readonly RetainSink retain = RetainProperties;
        private static readonly ApplySink apply = ApplyProperty;
        private static readonly ReadSink read = ReadProperty;
        private static readonly ReleaseSink release = ReleaseProperties;
        private static readonly ICustomMarshaler properties = OpaqueReferenceMarshaler.GetInstance(null);
        private static MethodInfo processEvent;
        private static readonly InstallCallbacksSink install = InstallCallbacks;
        private static readonly RetainActionSink hold = RetainAction;
        private static readonly NotificationSink notify = Notify;
        private static volatile Delegate[] registered;
        private static readonly object gate = new object();
        private static Delegate nextScreen;
        private static readonly Dictionary<uint, KeyValuePair<Delegate, ulong>> captures
            = new Dictionary<uint, KeyValuePair<Delegate, ulong>>();

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int InstallCallbacksSink(IntPtr borrowed);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int RetainActionSink(uint image, IntPtr borrowed, ulong task);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int NotificationSink(int kind, uint handle, IntPtr data, int count);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_ui_enable_services_v1", ExactSpelling = true)]
        private static extern int EnableServices(IntPtr register, IntPtr retainAction, IntPtr notification);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int UiEventSink(uint window, uint type, uint source, uint destination,
            int arg1, int arg2, int arg3, float left, float top, float right, float bottom);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_ui_enable_events", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int UiTextEventSink(uint window, uint type, uint source, uint destination,
            int arg1, int arg2, int arg3, IntPtr text, int length);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_ui_enable_text_events_v1", ExactSpelling = true)]
        private static extern int EnableText(IntPtr callback);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr RetainSink(IntPtr getter, IntPtr setter);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ApplySink(IntPtr token, uint window, uint property, ushort kind, IntPtr data, int size);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ReadSink(IntPtr token, uint window, uint property, ushort kind);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void ReleaseSink(IntPtr token);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_ui_enable_properties", ExactSpelling = true)]
        private static extern int EnableProperties(IntPtr retainCallback, IntPtr applyCallback, IntPtr releaseCallback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_ui_enable_property_getter_v1", ExactSpelling = true)]
        private static extern int EnableGetter(IntPtr callback);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(sink)) != 1)
                throw new InvalidOperationException("Unable to initialize the UI event bridge.");
            if (EnableText(Marshal.GetFunctionPointerForDelegate(textSink)) != 1)
                throw new InvalidOperationException("Unable to initialize the UI text event bridge.");
            if (EnableServices(Marshal.GetFunctionPointerForDelegate(install),
                Marshal.GetFunctionPointerForDelegate(hold), Marshal.GetFunctionPointerForDelegate(notify)) != 1)
                throw new InvalidOperationException("Unable to initialize UI service callbacks.");
            if (EnableProperties(Marshal.GetFunctionPointerForDelegate(retain),
                Marshal.GetFunctionPointerForDelegate(apply), Marshal.GetFunctionPointerForDelegate(release)) != 1)
                throw new InvalidOperationException("Unable to initialize the UI property bridge.");
            if (EnableGetter(Marshal.GetFunctionPointerForDelegate(read)) != 1)
                throw new InvalidOperationException("Unable to initialize the UI getter bridge.");
        }

        // All IUnknowns belong to the P/Invoke caller. Publish one complete
        // group of managed delegates, including an explicit all-null group.
        private static Delegate Borrow(IntPtr value)
        {
            return value == IntPtr.Zero ? null : (Delegate)Marshal.GetObjectForIUnknown(value);
        }

        private static int InstallCallbacks(IntPtr borrowed)
        {
            try
            {
                var callbacks = new Delegate[7];
                for (int i = 0; i < callbacks.Length; ++i)
                    callbacks[i] = Borrow(Marshal.ReadIntPtr(borrowed, i * IntPtr.Size));
                registered = callbacks;
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Unable to register UI callbacks: " + error);
                return 0;
            }
        }

        private static int RetainAction(uint image, IntPtr borrowed, ulong task)
        {
            try
            {
                Delegate action = Borrow(borrowed);
                lock (gate)
                {
                    if (image == 0)
                        nextScreen = action;
                    else if (action != null)
                        captures.Add(image, new KeyValuePair<Delegate, ulong>(action, task));
                }
                return 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Unable to retain UI action: " + error);
                return 0;
            }
        }

        // Service notifications are dispatched on the simulator thread.
        // Remove one-shot delegates first: their handlers may enqueue more.
        private static int Notify(int kind, uint handle, IntPtr data, int count)
        {
            try
            {
                Delegate callback;
                object[] args;
                if (kind == 7)
                {
                    lock (gate) { callback = nextScreen; nextScreen = null; }
                    args = new object[0];
                }
                else if (kind == 8)
                {
                    KeyValuePair<Delegate, ulong> entry;
                    lock (gate)
                    {
                        if (!captures.TryGetValue(handle, out entry))
                            return 0;
                        captures.Remove(handle);
                    }
                    callback = entry.Key;
                    args = new object[] { entry.Value, null, 0, false };
                }
                else
                {
                    Delegate[] callbacks = registered;
                    if (callbacks == null || kind < 1 || kind > 6 || callbacks[kind] == null)
                        return 0;
                    callback = callbacks[kind];
                    if (kind == 1)
                        args = new object[0];
                    else if (kind == 2)
                    {
                        if (count != 10 || data == IntPtr.Zero)
                            return -1;
                        args = new object[10];
                        for (int i = 0; i < args.Length; ++i)
                        {
                            uint value = unchecked((uint)Marshal.ReadInt32(data, i * sizeof(int)));
                            args[i] = i == 3 || i == 7 ? (object)(value != 0) : value;
                        }
                    }
                    else if (kind == 3)
                        args = new object[] { handle };
                    else
                    {
                        string text = count == 0 ? string.Empty : Marshal.PtrToStringUni(data, count);
                        args = kind == 5 ? new object[] { unchecked((int)handle), text } : new object[] { text };
                    }
                }
                if (callback == null)
                    return 0;
                callback.DynamicInvoke(args);
                return 1;
            }
            catch (Exception error)
            {
                return ManagedTaskBridge.CallbackStatus("UI callback " + kind, handle, error, -1);
            }
        }

        // The P/Invoke caller owns both IUnknowns. Keep their managed targets, since
        // the layout setters run only after the control has loaded its children.
        private static IntPtr RetainProperties(IntPtr getter, IntPtr setter)
        {
            try
            {
                var pair = new Delegate[] {
                    getter == IntPtr.Zero ? null : (Delegate)Marshal.GetObjectForIUnknown(getter),
                    setter == IntPtr.Zero ? null : (Delegate)Marshal.GetObjectForIUnknown(setter)
                };
                return properties.MarshalManagedToNative(pair);
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Unable to retain UI property delegates: " + error);
                return IntPtr.Zero;
            }
        }

        private static void ReleaseProperties(IntPtr token)
        {
            properties.CleanUpNativeData(token);
        }

        // A custom getter runs synchronously. The class accessor never
        // publishes its temporary result through a generic property read.
        // The status here indicates whether the managed invocation ran.
        private static int ReadProperty(IntPtr token, uint window, uint property, ushort kind)
        {
            try
            {
                var pair = (Delegate[])properties.MarshalNativeToManaged(token);
                var getter = pair[0];
                var signature = getter.GetType().GetMethod("Invoke");
                if (signature == null || signature.GetParameters().Length != 0 || signature.ReturnType == typeof(void))
                    throw new ArgumentException("Expected a parameterless UI property getter.");
                getter.DynamicInvoke(new object[0]);
                return 1;
            }
            catch (Exception error)
            {
                return ManagedTaskBridge.CallbackStatus("UI property getter " + property, window, error, 0);
            }
        }

        // Only contiguous float fields may consume a point or rectangle.
        // Never let PtrToStructure interpret layout bytes as references.
        private static bool Coordinates(Type type, int components)
        {
            if (components == 1)
                return type == typeof(float);
            if (!type.IsValueType || !type.IsLayoutSequential)
                return false;
            var fields = type.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
            if (fields.Length != 2 && fields.Length != components)
                return false;
            foreach (var field in fields)
                if (!Coordinates(field.FieldType, components / fields.Length))
                    return false;
            return true;
        }

        private static bool Accepts(ushort kind, Type type)
        {
            switch (kind)
            {
                case 2: return type == typeof(bool);
                case 3: return type == typeof(sbyte);
                case 4: return type == typeof(short);
                case 5: return type == typeof(int);
                case 6: return type == typeof(long);
                case 7: return type == typeof(byte);
                case 8: return type == typeof(ushort);
                case 9: return type == typeof(uint);
                case 10: return type == typeof(ulong);
                case 11: return type == typeof(float);
                case 16: return Coordinates(type, 4);
                case 17: return Coordinates(type, 2);
                default: return false;
            }
        }

        private static int ApplyProperty(IntPtr token, uint window, uint property, ushort kind,
            IntPtr data, int size)
        {
            try
            {
                var pair = (Delegate[])properties.MarshalNativeToManaged(token);
                var setter = pair[1];
                var type = setter.Method.GetParameters()[0].ParameterType;
                object value;
                if (kind == 18 && type == typeof(string) && size >= 0 && (size & 1) == 0)
                    value = size == 0 ? string.Empty : Marshal.PtrToStringUni(data, size / 2);
                else if (Accepts(kind, type) && size > 0 && Marshal.SizeOf(type) == size)
                    value = Marshal.PtrToStructure(data, type);
                else
                    throw new ArgumentException("Unexpected UI property type or size.");
                setter.DynamicInvoke(value);
                return 1;
            }
            catch (Exception error)
            {
                return ManagedTaskBridge.CallbackStatus("UI property 0x" + property.ToString("X8"), window, error, 0);
            }
        }

        /// <summary>
        /// A complex hit starts inside the window. Report its by-reference result
        /// independently of the handled bit returned by ProcessEventCallback.
        /// </summary>
        private static int Dispatch(uint window, uint type, uint source, uint destination,
            int arg1, int arg2, int arg3, float left, float top, float right, float bottom)
        {
            bool result = type == 19;
            return Deliver(type, source, result, new object[]
            {
                window, type, source, destination, arg1, arg2, arg3,
                left, top, right, bottom, result, null
            });
        }

        // A text field starts every text event with the result true.
        private static int DispatchText(uint window, uint type, uint source, uint destination,
            int arg1, int arg2, int arg3, IntPtr text, int length)
        {
            string value = length == 0 ? "" : Marshal.PtrToStringUni(text, length);
            return Deliver(type, source, true, new object[]
            {
                window, type, source, destination, arg1, arg2, arg3,
                0f, 0f, 0f, 0f, true, value
            });
        }

        // The result travels in bit one only when the sender asked for one.
        private static int Deliver(uint type, uint source, bool asked, object[] arguments)
        {
            try
            {
                Delegate[] callbacks = registered;
                if (callbacks != null && callbacks[0] == null)
                    return arguments[12] != null ? 2 : 0;
                object handled = callbacks == null
                    ? (processEvent ?? (processEvent = Find())).Invoke(null, arguments)
                    : callbacks[0].DynamicInvoke(arguments);
                int status = handled is bool && (bool)handled ? 1 : 0;
                return asked && (bool)arguments[11] ? status | 2 : status;
            }
            catch (Exception error)
            {
                ManagedTaskBridge.CallbackFailed("UI event 0x" + type.ToString("X8"), source, error);
                return asked ? 2 : 0;
            }
        }

        internal static MethodInfo Find()
        {
            foreach (Assembly assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                Type manager = assembly.GetType(UiManagerType, false);
                if (manager == null)
                    continue;
                MethodInfo method = manager.GetMethod(EntryPoint,
                    BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
                if (method != null && method.ReturnType == typeof(bool)
                    && method.GetParameters().Length == 13)
                    return method;
            }
            throw new MissingMethodException(UiManagerType, EntryPoint);
        }
    }
}
