using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Owns one synchronous placement callback until the native search returns.</summary>
    public sealed class PlacementValidator : ICustomMarshaler
    {
        private delegate bool Listener(float x, float y, float z, float angle);

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int Validate(float x, float y, float z, float angle);

        private static readonly PlacementValidator instance = new PlacementValidator();

        public static ICustomMarshaler GetInstance(string cookie)
        {
            return instance;
        }

        public IntPtr MarshalManagedToNative(object value)
        {
            if (value == null)
                return IntPtr.Zero;
            var handler = value as Delegate;
            if (handler == null)
                throw new MarshalDirectiveException("Expected a placement delegate.");

            // Bind Invoke so instance targets and multicast delegates retain their semantics.
            var listener = (Listener)Delegate.CreateDelegate(typeof(Listener), handler,
                handler.GetType().GetMethod("Invoke"));
            Validate validate = (x, y, z, angle) =>
            {
                try
                {
                    return listener(x, y, z, angle) ? 1 : 0;
                }
                catch (Exception error)
                {
                    ManagedTaskBridge.CallbackFailed("placement check", 0, error);
                    return ManagedTaskBridge.ScriptFault;
                }
            };
            IntPtr address = Marshal.GetFunctionPointerForDelegate(validate);
            var root = GCHandle.Alloc(validate);
            try
            {
                IntPtr descriptor = Marshal.AllocCoTaskMem(3 * IntPtr.Size);
                Marshal.WriteIntPtr(descriptor, new IntPtr(1));
                Marshal.WriteIntPtr(descriptor, IntPtr.Size, address);
                Marshal.WriteIntPtr(descriptor, 2 * IntPtr.Size, GCHandle.ToIntPtr(root));
                return descriptor;
            }
            catch
            {
                root.Free();
                throw;
            }
        }

        public void CleanUpNativeData(IntPtr descriptor)
        {
            if (descriptor == IntPtr.Zero)
                return;
            GCHandle.FromIntPtr(Marshal.ReadIntPtr(descriptor, 2 * IntPtr.Size)).Free();
            Marshal.FreeCoTaskMem(descriptor);
        }

        public object MarshalNativeToManaged(IntPtr value)
        {
            throw new NotSupportedException("Placement validators are input arguments.");
        }

        public void CleanUpManagedData(object value) { }

        public int GetNativeDataSize() { return IntPtr.Size; }
    }
}
