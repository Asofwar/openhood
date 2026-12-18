using System;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Mono.Cecil;
using OpenHood.Compat;

internal static class PlacementValidatorTests
{
    private delegate bool Check(float x, float y, float z, float angle);

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate int Test(float x, float y, float z, float angle);

    private static void Require(bool value, string name)
    {
        if (!value)
            throw new InvalidOperationException(name);
    }

    private static void CheckBinding(bool depth)
    {
        using (var assembly = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = assembly.MainModule;
            var world = new TypeDefinition("ScriptCore", "World", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(world);
            var native = new ModuleReference("Sims3Common.dll");
            module.ModuleReferences.Add(native);
            var method = new MethodDefinition("Place", MethodAttributes.Static | MethodAttributes.PInvokeImpl,
                module.TypeSystem.Boolean);
            method.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl,
                depth ? "World_FindGoodLocationAtCustomDepth" : "World_FindGoodLocation", native);
            for (int i = 0; i < (depth ? 17 : 15); ++i)
                method.Parameters.Add(new ParameterDefinition(i == 8
                    ? module.ImportReference(typeof(Delegate)) : i == 9
                    ? module.ImportReference(typeof(ulong[])) : module.TypeSystem.Int32));
            method.Parameters[8].MarshalInfo = new MarshalInfo(NativeType.IntF);
            method.Parameters[8].HasFieldMarshal = true;
            method.Parameters[9].MarshalInfo = new SafeArrayMarshalInfo { ElementType = VariantType.UI8 };
            method.Parameters[9].HasFieldMarshal = true;
            world.Methods.Add(method);
            assembly.Write(image);
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes("ScriptCore\t"
                + method.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\toh_place\n"));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "placement alias consumed");
            using (var result = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var after = result.MainModule.GetType("ScriptCore.World").Methods[0];
                var info = after.Parameters[8].MarshalInfo as CustomMarshalInfo;
                Require(info != null && info.ManagedType.FullName == typeof(PlacementValidator).FullName,
                    "placement validator marshaler missing");
                Require(after.PInvokeInfo.EntryPoint == "oh_place", "placement alias missing");
                var ids = after.Parameters[9].MarshalInfo as CustomMarshalInfo;
                Require(ids != null && ids.ManagedType.FullName == typeof(SlotNamesMarshaler).FullName
                    && ids.Cookie == "object-ids", "placement exclusions lost");
                for (int i = 0; i < after.Parameters.Count; ++i)
                    Require(i == 8 || i == 9 || !after.Parameters[i].HasMarshalInfo,
                        "redirect changed adjacent argument");
            }
        }
    }

    private static void CheckOriginalInterfaces(Check listener)
    {
        var bridge = typeof(OpaqueReferenceMarshaler).Assembly.GetType(
            "OpenHood.Compat.DelegateLeaseBridge", true);
        const System.Reflection.BindingFlags flags =
            System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic;
        var acquire = bridge.GetMethod("Acquire", flags);
        var release = bridge.GetMethod("Release", flags);
        var handles = OpaqueReferenceMarshaler.GetInstance(string.Empty);
        IntPtr original = Marshal.GetIUnknownForObject(listener);
        try
        {
            IntPtr token = (IntPtr)acquire.Invoke(null, new object[] { 0u, original });
            Require(token != IntPtr.Zero, "missing original delegate token");
            try
            {
                Require(object.ReferenceEquals(listener, handles.MarshalNativeToManaged(token)),
                    "unexpected callback identity");
            }
            finally
            {
                release.Invoke(null, new object[] { 0u, token });
            }
            Require(handles.MarshalNativeToManaged(token) == null, "leaked temporary delegate");
            IntPtr state = (IntPtr)acquire.Invoke(null, new object[] { 1u, original });
            Require(state != IntPtr.Zero, "missing original placement descriptor");
            try
            {
                var address = Marshal.ReadIntPtr(state, IntPtr.Size);
                var check = Marshal.GetDelegateForFunctionPointer(address, typeof(Test));
                Require((int)check.DynamicInvoke(2f, 3f, 5f, 7f) == 1, "wrong original placement arguments");
            }
            finally
            {
                release.Invoke(null, new object[] { 1u, state });
            }
            IntPtr entry = (IntPtr)acquire.Invoke(null, new object[] { 2u, original });
            Require(entry != IntPtr.Zero && entry != original, "missing original callable entry");
            release.Invoke(null, new object[] { 2u, entry });
            GC.Collect();
            GC.WaitForPendingFinalizers();
            var call = Marshal.GetDelegateForFunctionPointer(entry, typeof(Check));
            Require((bool)call.DynamicInvoke(2f, 3f, 5f, 7f), "wrong original callable arguments");
            Require(object.ReferenceEquals(listener, Marshal.GetObjectForIUnknown(original)),
                "original caller lost its delegate");
        }
        finally
        {
            Marshal.Release(original);
        }
    }

    public static int Main()
    {
        CheckBinding(false);
        CheckBinding(true);
        var marshal = PlacementValidator.GetInstance(string.Empty);
        Require(marshal.MarshalManagedToNative(null) == IntPtr.Zero, "null validator");
        Check listener = (x, y, z, angle) =>
        {
            if (x < 0)
                throw new InvalidOperationException("synthetic rejection");
            return x == 2 && y == 3 && z == 5 && angle == 7;
        };
        CheckOriginalInterfaces(listener);
        IntPtr state = marshal.MarshalManagedToNative(listener);
        try
        {
            GC.Collect();
            GC.WaitForPendingFinalizers();
            IntPtr address = Marshal.ReadIntPtr(state, IntPtr.Size);
            var check = Marshal.GetDelegateForFunctionPointer(address, typeof(Test));
            Require((int)check.DynamicInvoke(2f, 3f, 5f, 7f) == 1, "arguments changed");
            Require((int)check.DynamicInvoke(3f, 2f, 5f, 7f) == 0, "rejection ignored");
            var previous = Console.Error;
            using (var reported = new StringWriter())
            {
                try
                {
                    Console.SetError(reported);
                    Require((int)check.DynamicInvoke(-1f, 2f, 5f, 7f) == -1, "managed fault lost");
                    Require(reported.ToString().Contains("synthetic rejection"), "missing fault diagnostic");
                }
                finally
                {
                    Console.SetError(previous);
                }
            }
        }
        finally
        {
            marshal.CleanUpNativeData(state);
        }
        Console.WriteLine("Placement validation passed.");
        return 0;
    }
}
