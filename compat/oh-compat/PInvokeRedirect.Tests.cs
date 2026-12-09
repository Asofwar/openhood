using System;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Mono.Cecil;
using OpenHood.Compat;

internal static class PInvokeRedirectTests
{
    [DllImport("Sims3Common", EntryPoint = "Shared", CallingConvention = CallingConvention.Cdecl,
        CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.I1)]
    private static extern bool Aliased([MarshalAs(UnmanagedType.LPStr)] string value);

    [DllImport("Sims3Common.dll", EntryPoint = "Shared")]
    private static extern int Unchanged(int value);

    [DllImport("UTFConnector.dll", EntryPoint = "OriginalOpaque")]
    private static extern Type Opaque(Array first, int unmodified, object last);

    [DllImport("kernel32.dll", EntryPoint = "Shared")]
    private static extern IntPtr Unrelated();

    public static int Main()
    {
        byte[] original = File.ReadAllBytes(typeof(PInvokeRedirectTests).Assembly.Location);
        using (var input = AssemblyDefinition.ReadAssembly(new MemoryStream(original)))
        {
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(Row(input, "Aliased", "oh_alias")
                + Row(input, "Opaque", "\t0,1,3")));
            byte[] rewritten = PInvokeRedirect.Rewrite(original);
            Require(PInvokeRedirect.Clear(), "all adjustments applied");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var before = Find(input, "Aliased");
                var after = Find(output, "Aliased");
                Require(after.PInvokeInfo.EntryPoint == "oh_alias", "alias");
                Require(after.PInvokeInfo.Module.Name == before.PInvokeInfo.Module.Name
                    && after.PInvokeInfo.Attributes == before.PInvokeInfo.Attributes, "import flags");
                Require(after.Attributes == before.Attributes && after.ImplAttributes == before.ImplAttributes, "method flags");
                Require(after.Parameters[0].MarshalInfo.NativeType == before.Parameters[0].MarshalInfo.NativeType
                    && after.MethodReturnType.MarshalInfo.NativeType == before.MethodReturnType.MarshalInfo.NativeType,
                    "existing marshal info");
                Require(Find(output, "Unchanged").PInvokeInfo.EntryPoint == "Shared", "unselected sibling");
                Require(Find(output, "Unrelated").PInvokeInfo.EntryPoint == "Shared", "unrelated import");

                var opaque = Find(output, "Opaque");
                Require(opaque.PInvokeInfo.EntryPoint == "OriginalOpaque", "opaque-only entry point");
                Require(opaque.MethodReturnType.HasFieldMarshal && IsOpaque(opaque.MethodReturnType.MarshalInfo), "result marker");
                Require(opaque.Parameters[0].HasFieldMarshal && IsOpaque(opaque.Parameters[0].MarshalInfo), "first marker");
                Require(!opaque.Parameters[1].HasMarshalInfo, "untouched middle argument");
                Require(opaque.Parameters[2].HasFieldMarshal && IsOpaque(opaque.Parameters[2].MarshalInfo), "last marker");
            }
            RejectRewrite(input, original, "Aliased", "\t1");
            RejectRewrite(input, original, "Opaque", "\t2");
            RejectRewrite(input, original, "Opaque", "\t4");
            RejectRewrite(input, original, "Unrelated", "oh_denied");
            Require(Throws<FormatException>(() => PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(
                Row(input, "Opaque", "\t1,1")))), "duplicate positions rejected");
            Require(Throws<FormatException>(() => PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(
                Row(input, "Aliased", "oh_duplicate") + Row(input, "Unchanged", "oh_duplicate")))), "duplicate aliases rejected");
        }

        var marshaler = OpaqueReferenceMarshaler.GetInstance(string.Empty);
        Require(marshaler.MarshalManagedToNative(null) == IntPtr.Zero, "null argument");
        Require(marshaler.MarshalNativeToManaged(IntPtr.Zero) == null, "null result");
        Require(marshaler.MarshalNativeToManaged(new IntPtr(-1)) == null, "foreign result");
        marshaler.CleanUpNativeData(new IntPtr(-1));
        object value = new object();
        IntPtr pointer = marshaler.MarshalManagedToNative(value);
        Require(pointer != IntPtr.Zero && ReferenceEquals(marshaler.MarshalNativeToManaged(pointer), value), "live owned handle");
        marshaler.CleanUpNativeData(pointer);
        marshaler.CleanUpNativeData(pointer);
        Require(marshaler.MarshalNativeToManaged(pointer) == null, "released owned handle");
        Console.WriteLine("P/Invoke adjustments passed.");
        return 0;
    }

    private static bool IsOpaque(MarshalInfo marshal)
    {
        var custom = marshal as CustomMarshalInfo;
        return custom != null && custom.ManagedType.FullName == typeof(OpaqueReferenceMarshaler).FullName;
    }

    private static void RejectRewrite(AssemblyDefinition input, byte[] original, string method, string fields)
    {
        PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(Row(input, method, fields)));
        Require(Throws<InvalidOperationException>(() => PInvokeRedirect.Rewrite(original)), "invalid adjustment rejected");
        Require(!PInvokeRedirect.Clear(), "invalid adjustment unconsumed");
    }

    private static string Row(AssemblyDefinition assembly, string method, string fields)
    {
        return assembly.Name.Name + "\t"
            + Find(assembly, method).MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\t" + fields + "\n";
    }

    private static MethodDefinition Find(AssemblyDefinition assembly, string name)
    {
        foreach (var method in assembly.MainModule.GetType(typeof(PInvokeRedirectTests).FullName).Methods)
            if (method.Name == name)
                return method;
        throw new InvalidOperationException("Fixture method missing: " + name);
    }

    private static bool Throws<T>(Action action) where T : Exception
    {
        try
        {
            action();
            return false;
        }
        catch (T)
        {
            return true;
        }
    }

    private static void Require(bool condition, string scenario)
    {
        if (!condition)
            throw new InvalidOperationException("Synthetic P/Invoke check failed: " + scenario);
    }
}
