using System;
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
        private static readonly RetainSink retain = RetainProperties;
        private static readonly ApplySink apply = ApplyProperty;
        private static readonly ReleaseSink release = ReleaseProperties;
        private static readonly ICustomMarshaler properties = OpaqueReferenceMarshaler.GetInstance(null);
        private static MethodInfo processEvent;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int UiEventSink(uint window, uint type, uint source, uint destination,
            int arg1, int arg2, int arg3, float left, float top, float right, float bottom);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_ui_enable_events", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr RetainSink(IntPtr getter, IntPtr setter);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int ApplySink(IntPtr token, uint window, uint property, ushort kind, IntPtr data, int size);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void ReleaseSink(IntPtr token);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_ui_enable_properties", ExactSpelling = true)]
        private static extern int EnableProperties(IntPtr retainCallback, IntPtr applyCallback, IntPtr releaseCallback);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(sink)) != 1)
                throw new InvalidOperationException("Unable to initialize the UI event bridge.");
            if (EnableProperties(Marshal.GetFunctionPointerForDelegate(retain),
                Marshal.GetFunctionPointerForDelegate(apply), Marshal.GetFunctionPointerForDelegate(release)) != 1)
                throw new InvalidOperationException("Unable to initialize the UI property bridge.");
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
                if (error is TargetInvocationException && error.InnerException != null)
                    error = error.InnerException;
                Console.Error.WriteLine("UI property 0x" + property.ToString("X8")
                    + " for window " + window + " failed in script: " + error);
                return 0;
            }
        }

        /// <summary>
        /// Calls <c>UIManager.ProcessEventCallback</c> as TS3W's event post does: the float
        /// arguments carry the window area for message 0xF and are zero otherwise, the result
        /// starts false and the text is null. A script fault is
        /// reported and the event is treated as unhandled, as the native host continues.
        /// </summary>
        private static int Dispatch(uint window, uint type, uint source, uint destination,
            int arg1, int arg2, int arg3, float left, float top, float right, float bottom)
        {
            try
            {
                MethodInfo method = processEvent ?? (processEvent = Find());
                var arguments = new object[]
                {
                    window, type, source, destination, arg1, arg2, arg3,
                    left, top, right, bottom, false, null
                };
                object handled = method.Invoke(null, arguments);
                return handled is bool && (bool)handled ? 1 : 0;
            }
            catch (TargetInvocationException error)
            {
                Report(type, source, error.InnerException ?? error);
                return 0;
            }
            catch (Exception error)
            {
                Report(type, source, error);
                return 0;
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

        private static void Report(uint type, uint source, Exception error)
        {
            while (error is TargetInvocationException && error.InnerException != null)
                error = error.InnerException;
            Console.Error.WriteLine("UI event 0x" + type.ToString("X8") + " for window " + source
                + " failed in script: " + error.GetType().FullName + ": " + error.Message
                + Environment.NewLine + error.StackTrace);
        }
    }
}
