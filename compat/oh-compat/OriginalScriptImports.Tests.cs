using System;
using System.IO;
using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.InteropServices;
using OpenHood.Compat;

// Runs against the generated original export names with no P/Invoke redirection.
internal static class OriginalScriptImportsTests
{
    private const string Library = "OpenHoodTaskBridge";

    [DllImport(Library, EntryPoint = "StreamHost_Create", ExactSpelling = true)]
    private static extern uint Create();
    [DllImport(Library, EntryPoint = "StreamHost_SetPosition", ExactSpelling = true)]
    private static extern int Seek(uint stream, int offset, int origin);
    [DllImport(Library, EntryPoint = "StreamHost_GetPosition", ExactSpelling = true)]
    private static extern int Position(uint stream);
    [DllImport(Library, EntryPoint = "StreamHost_Close", ExactSpelling = true)]
    private static extern void Close(uint stream);
    [DllImport(Library, EntryPoint = "Serializer_ReadFastFields", ExactSpelling = true)]
    private static extern int ReadWithToken(IntPtr value,
        [MarshalAs(UnmanagedType.CustomMarshaler, MarshalTypeRef = typeof(OpaqueReferenceMarshaler))]
        Array table, uint stream);

    private sealed class Row
    {
        public int Count;
        public byte Flag;
        public ulong Index;
    }

    private static void Require(bool condition, string operation)
    {
        if (!condition) throw new InvalidOperationException(operation);
    }

    private static void Enable(Type bridge)
    {
        bridge.GetMethod("Enable", BindingFlags.Static | BindingFlags.NonPublic).Invoke(null, null);
    }

    private static Array MakeTable()
    {
        var assembly = AppDomain.CurrentDomain.DefineDynamicAssembly(
            new AssemblyName("ScriptCore"), AssemblyBuilderAccess.Run);
        var module = assembly.DefineDynamicModule("Fields");
        var builder = module.DefineType("ScriptCore.PersistFastField", TypeAttributes.Public
            | TypeAttributes.SequentialLayout | TypeAttributes.Sealed, typeof(ValueType));
        builder.DefineField("mPersistedTypeCode", typeof(uint), FieldAttributes.Public);
        builder.DefineField("mRuntimeFieldHandleOrOffset", typeof(IntPtr), FieldAttributes.Public);
        var field = builder.CreateType();
        var codes = new uint[] { 3, 9, 15, 99 };
        var names = new[] { "Flag", "Count", "Index", "Flag" };
        var table = Array.CreateInstance(field, codes.Length);
        for (int i = 0; i < codes.Length; ++i)
        {
            var row = Activator.CreateInstance(field);
            field.GetField("mPersistedTypeCode").SetValue(row, codes[i]);
            field.GetField("mRuntimeFieldHandleOrOffset").SetValue(row,
                SerializerBridge.Capture(typeof(Row).GetField(names[i])).Value);
            table.SetValue(row, i);
        }
        return table;
    }

    private static void VerifyFields()
    {
        var table = MakeTable();
        Require(OriginalScriptImports.LookupFieldOffsets(table) == 13, "mixed packed width");
        var rejected = table.GetValue(3);
        Require((uint)rejected.GetType().GetField("mPersistedTypeCode").GetValue(rejected) == 0
            && (IntPtr)rejected.GetType().GetField("mRuntimeFieldHandleOrOffset").GetValue(rejected)
                == new IntPtr(-1), "unsupported field cleared in the caller's table");
        var source = new Row { Count = -733, Flag = 249, Index = 0xFFFFFFFF00000001UL };
        var result = new Row();
        uint stream = Create();
        Require(stream != 0, "create stream");
        try
        {
            Require(OriginalScriptImports.WriteFastFields(source, table, stream) != 0
                && Position(stream) == 13 && Seek(stream, 0, 0) == 0, "write packed fields");
            var marshaler = OpaqueReferenceMarshaler.GetInstance(string.Empty);
            var expired = marshaler.MarshalManagedToNative(source);
            marshaler.CleanUpNativeData(expired);
            Require(ReadWithToken(expired, table, stream) == 0 && Position(stream) == 0,
                "stale root does not consume data");
            Require(OriginalScriptImports.ReadFastFields(null, table, stream) != 0
                && Position(stream) == 13 && Seek(stream, 0, 0) == 0, "skip without an object");
            Require(OriginalScriptImports.ReadFastFields(result, table, stream) != 0
                && source.Count == result.Count && source.Flag == result.Flag
                && source.Index == result.Index, "field round trip");
        }
        finally { Close(stream); }
        Require(OriginalScriptImports.ReadFastFields(result, table, stream) == 0, "closed stream");
    }

    private static object LayoutOf(Array table)
    {
        object layouts = typeof(SerializerBridge).GetField("layouts", BindingFlags.Static | BindingFlags.NonPublic)
            .GetValue(null);
        var arguments = new object[] { table, null };
        Require((bool)layouts.GetType().GetMethod("TryGetValue").Invoke(layouts, arguments), "the table has a layout");
        return arguments[1];
    }

    // Every save makes new field tables for the same classes.
    private static void VerifySharedLayouts()
    {
        var first = MakeTable();
        var second = MakeTable();
        Require(OriginalScriptImports.LookupFieldOffsets(first) == 13
            && OriginalScriptImports.LookupFieldOffsets(second) == 13, "two tables of one class");
        var prefix = Array.CreateInstance(second.GetType().GetElementType(), 2);
        Array.Copy(second, prefix, 2);
        var source = new Row { Count = 71, Flag = 5, Index = 9 };
        uint stream = Create();
        try
        {
            Require(OriginalScriptImports.WriteFastFields(source, first, stream) != 0
                && OriginalScriptImports.WriteFastFields(source, second, stream) != 0
                && Position(stream) == 26, "both tables write all fields");
            Require(OriginalScriptImports.WriteFastFields(source, prefix, stream) != 0
                && Position(stream) == 31 && Seek(stream, 26, 0) >= 0 && Position(stream) == 26,
                "a shorter table writes its own fields");
            var result = new Row { Index = 3 };
            Require(OriginalScriptImports.ReadFastFields(result, prefix, stream) != 0
                && result.Count == 71 && result.Flag == 5 && result.Index == 3, "a shorter table reads its own fields");
        }
        finally { Close(stream); }
        Require(ReferenceEquals(LayoutOf(first), LayoutOf(second)), "the same fields are compiled once");
        Require(!ReferenceEquals(LayoutOf(first), LayoutOf(prefix)), "other fields are compiled for themselves");
    }

    private static void VerifyAssembly()
    {
        var assembly = typeof(Row).Assembly;
        ulong crc = ulong.MaxValue;
        foreach (byte value in File.ReadAllBytes(assembly.Location))
        {
            crc ^= (ulong)value << 56;
            for (int bit = 0; bit < 8; ++bit)
                crc = (crc << 1) ^ ((crc >> 63) == 0 ? 0UL : 0x42F0E1EBA9EA3693UL);
        }
        object hash = OriginalScriptImports.GetAssemblyHashCode(assembly);
        Require(hash is ulong && (ulong)hash == ~crc, "boxed CRC of the source image");
        Require(OriginalScriptImports.GetAssemblyHashCode(null) == null, "null assembly");
    }

    [DllImport(Library, EntryPoint = "Command_RegisterCommandImpl", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern sbyte Register(string name, string help, IntPtr handler, int hidden);
    [DllImport(Library, EntryPoint = "Command_GetCommandListImpl", ExactSpelling = true)]
    private static extern IntPtr ListCommands();
    [DllImport(Library, EntryPoint = "Command_GetCommandHelpImpl", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern IntPtr Help(string name);
    [DllImport(Library, EntryPoint = "Command_ExecuteCommandStringImpl", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern sbyte Execute(string text);
    [DllImport(Library, EntryPoint = "Command_UnregisterCommandImpl", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern void Unregister(string name);
    [DllImport(Library, EntryPoint = "Simulator_EnableYieldAnalysis", ExactSpelling = true)]
    private static extern void Analyze(IntPtr task, IntPtr method, IntPtr call);
    [DllImport(Library, EntryPoint = "Simulator_SleepImpl", ExactSpelling = true)]
    private static extern sbyte Sleep(uint ticks);
    [DllImport("oleaut32.dll", ExactSpelling = true)]
    private static extern int VariantClear(IntPtr value);

    private static string TakeString(IntPtr value)
    {
        Require(value != IntPtr.Zero, "non-null variant");
        try
        {
            Require(Marshal.ReadInt16(value) == 8, "BSTR variant");
            return Marshal.PtrToStringBSTR(Marshal.ReadIntPtr(value, 8));
        }
        finally
        {
            int status = VariantClear(value);
            Marshal.FreeHGlobal(value);
            Require(status == 0, "clear variant");
        }
    }

    private delegate void Command(object[] args);
    private delegate void Yield(ulong id);

    private static void VerifyDelegates()
    {
        int observed = 0;
        ulong yielded = 0;
        Command command = args => observed = (int)args[0];
        Yield callback = id => yielded = id;
        IntPtr handler = Marshal.GetIUnknownForObject(command);
        try { Require(Register("sample", "текст", handler, 0) == 1, "register COM command"); }
        finally { Marshal.Release(handler); }
        try
        {
            Require(TakeString(ListCommands()) == "sample - текст\n"
                && TakeString(Help("SAMPLE")) == "текст", "command variants");
            Require(Execute("sample -7") == 1 && observed == 0, "deferred execution");
            IntPtr sink = Marshal.GetIUnknownForObject(callback);
            try { Analyze(IntPtr.Zero, IntPtr.Zero, sink); }
            finally { Marshal.Release(sink); }
            try
            {
                ManagedTaskBridge.Start(175, () => Require(Sleep(1) == 1, "sleep returned"));
                ManagedTaskBridge.AdvanceTo(1);
                Require(observed == -7 && yielded == 175, "released interfaces keep rooted delegates");
            }
            finally { Analyze(IntPtr.Zero, IntPtr.Zero, IntPtr.Zero); }
        }
        finally { Unregister("sample"); }
        Require(Execute("sample -7") == 0, "unregistered command");
    }

    public static void Main()
    {
        Enable(typeof(SerializerBridge));
        Enable(typeof(SerializerBridge).Assembly.GetType("OpenHood.Compat.DelegateLeaseBridge", true));
        ManagedTaskBridge.EnableLegacyRegistration();
        VerifyFields();
        VerifySharedLayouts();
        VerifyAssembly();
        VerifyDelegates();
        Require(!OriginalScriptImports.AppendToScriptErrorFile(0, new[] { 'x', '\0', 'z' }),
            "invalid file handle with a counted char array");
    }
}
