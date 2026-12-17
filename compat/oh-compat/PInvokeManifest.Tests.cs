using System;
using System.Runtime.InteropServices;
using System.Text;
using OpenHood.Compat;

internal static class PInvokeManifestTests
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Triple
    {
        public float X;
        public float Y;
        public float Z;
    }

    private enum ShortCode : short { Zero }

    [DllImport("Sims3Common.dll", EntryPoint = "Probe", CharSet = CharSet.Unicode)]
    [return: MarshalAs(UnmanagedType.I1)]
    private static extern bool Probe(string text, ref int output, Triple packed,
        [MarshalAs(UnmanagedType.I4)] ShortCode code);

    [DllImport("UTFConnector", EntryPoint = "MakeTriple")]
    private static extern Triple MakeTriple([MarshalAs(UnmanagedType.LPStr)] string text);

    [DllImport("Sims3Common", EntryPoint = "Opaque")]
    private static extern object Opaque(object reference, [MarshalAs(UnmanagedType.IUnknown)] object explicitReference);

    [DllImport("Sims3Common", EntryPoint = "Narrow", CharSet = CharSet.Ansi)]
    private static extern int Narrow(char input, [MarshalAs(UnmanagedType.R8)] int scalar);

    [DllImport("Sims3Common", EntryPoint = "BStr")]
    [return: MarshalAs(UnmanagedType.BStr)]
    private static extern string BStr([MarshalAs(UnmanagedType.BStr)] string input);

    [DllImport("Sims3Common", EntryPoint = "TextResult")]
    [return: MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
    private static extern string TextResult();

    [DllImport("Sims3Common", EntryPoint = "ArrayResult")]
    [return: MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
    private static extern uint[] ArrayResult();

    [DllImport("OtherLibrary")]
    private static extern int SkipMe();

    [DllImport("UTFConnector", EntryPoint = "VoidWithMarshal")]
    [return: MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(PInvokeManifestTests))]
    private static extern void VoidWithMarshal([MarshalAs(UnmanagedType.LPWStr)] string locale);

    private static void Main()
    {
        var name = typeof(PInvokeManifestTests).Assembly.GetName().Name;
        var json = Encoding.UTF8.GetString(PInvokeManifest.Describe(Encoding.UTF8.GetBytes(name)));
        Require(json, "\"assembly\":\"" + name + "\"");
        Require(json, "\"class\":\"PInvokeManifestTests\"");
        Require(json, "\"module\":\"Sims3Common.dll\"");
        Require(json, "\"module\":\"UTFConnector\"");
        Require(json, "\"entry_point\":\"Probe\",\"result\":\"i8\"");
        Require(json, "\"entry_point\":\"MakeTriple\",\"result\":\"aggregate:12\"");
        Require(json, "\"entry_point\":\"VoidWithMarshal\",\"result\":\"void\"");
        Require(json, "\"entry_point\":\"Opaque\",\"result\":\"ptr\"");
        Require(json, "\"name\":\"text\",\"kind\":\"wstr\"");
        Require(json, "\"name\":\"text\",\"kind\":\"cstr\"");
        Require(json, "\"name\":\"output\",\"kind\":\"ptr\"");
        Require(json, "\"name\":\"packed\",\"kind\":\"aggregate:12\"");
        Require(json, "\"name\":\"code\",\"kind\":\"i16\",\"marshal\":\"I4\"");
        Require(json, "\"name\":\"reference\",\"kind\":\"ptr\",\"marshal\":null,\"opaque_reference\":true");
        Require(json, "\"name\":\"explicitReference\",\"kind\":\"ptr\",\"marshal\":\"IUnknown\",\"opaque_reference\":false");
        Require(json, "\"opaque_reference_result\":true");
        Require(json, "\"name\":\"input\",\"kind\":\"u16\"");
        Require(json, "\"name\":\"scalar\",\"kind\":\"i32\",\"marshal\":\"R8\"");
        Require(json, "\"entry_point\":\"BStr\",\"result\":\"bstr\"");
        Require(json, "\"name\":\"input\",\"kind\":\"bstr\"");
        Require(json, "\"entry_point\":\"TextResult\",\"result\":\"ptr\"");
        Require(json, "\"entry_point\":\"ArrayResult\",\"result\":\"ptr\"");
        foreach (var type in new[] { "System.String", "System.UInt32[]" })
            Require(json, "\"result_marshal\":\"CustomMarshaler\",\"result_type\":\"" + type
                + "\",\"result_marshaler\":\"" + typeof(OpaqueReferenceMarshaler).FullName);
        if (json.Contains("\"error\":\""))
            throw new InvalidOperationException("Synthetic declaration was rejected: " + json);
        if (json.Contains("SkipMe"))
            throw new InvalidOperationException("Unmonitored module leaked into the manifest.");
    }

    private static void Require(string json, string expected)
    {
        if (!json.Contains(expected))
            throw new InvalidOperationException("Manifest lacks " + expected + ": " + json);
    }
}
