using System;
using System.IO;
using Assembly = System.Reflection.Assembly;
using BindingFlags = System.Reflection.BindingFlags;
using MethodInfo = System.Reflection.MethodInfo;
using TargetInvocationException = System.Reflection.TargetInvocationException;
using System.Text;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;

public static class MethodReplacementTests
{
    private static int fixtures;

    private static int Main(string[] args)
    {
        if (args.Length == 2 && args[0] == "cache-child")
            return CacheChild(args[1]);
        Environment.SetEnvironmentVariable("OPENHOOD_REPLACEMENT_CACHE", "off");
        CachesRewrittenImagesAcrossProcesses();
        ParsesConfiguration();
        DispatchesByModeAndSwitchesAtRunTime();
        ShadowModeReportsMismatches();
        RecordsAndReplaysCalls();
        PassesGameTypesAsObjectsAndEnumsAsIntegers();
        RejectsIncompatibleReplacements();
        LeavesUnconfiguredImagesUntouched();
        EncodesValuesLosslessly();
        ReportsThePlan();
        Console.WriteLine("Method replacement tests passed.");
        return 0;
    }

    private static void ReportsThePlan()
    {
        string name = NextName();
        RegisterAll(name, false);
        MethodReplacement.Register(new ReplacementTarget(name + "-marked", name, "Fixture.Hashing", "Twice",
            "System.Int32(System.Int32)", typeof(MethodReplacementTests).GetMethod("Twice"), false, "Fixture.Marks.Score"));
        MethodReplacement.Configure(Encoding.UTF8.GetBytes(name + "-fold," + name + "-marked"));
        string plan = Encoding.UTF8.GetString(MethodReplacement.Plan());
        MethodReplacement.Clear();
        Check(plan == "assembly\t" + name + "\nmarker\tFixture.Marks\tScore\n", "plan: " + plan);
        Throws<FormatException>(() => MarkedMethods.Set(Encoding.UTF8.GetBytes("A\tB\t06000002,06000001")), "unsorted tokens");
        Throws<FormatException>(() => MarkedMethods.Set(Encoding.UTF8.GetBytes("A\tB\t02000001")), "not a method token");
        MarkedMethods.Set(Encoding.UTF8.GetBytes("A\tB\t06000001,0600000a\nA\tC\t\n"));
        int[] tokens;
        Check(MarkedMethods.TryGet("A", "B", out tokens) && tokens.Length == 2 && tokens[1] == 0x0600000a, "indexed tokens");
        Check(MarkedMethods.TryGet("A", "C", out tokens) && tokens.Length == 0, "indexed empty assembly");
        Check(!MarkedMethods.TryGet("A", "D", out tokens), "unindexed assembly");
        MarkedMethods.Set(new byte[0]);
    }

    // Slot numbers are part of the cache key, so the cache is checked in fresh processes.
    private static void CachesRewrittenImagesAcrossProcesses()
    {
        string directory = Path.Combine(Path.GetTempPath(), "oh-replacement-cache-" + Guid.NewGuid().ToString("N"));
        string image = Path.Combine(directory, "fixture.bin");
        Directory.CreateDirectory(directory);
        try
        {
            File.WriteAllBytes(image, CreateFixture("ReplacementCacheFixture"));
            Check(RunChild(image) == "miss 7", "first process rewrites");
            Check(Directory.GetFiles(directory, "*.img").Length == 1, "cache entry stored");
            Check(RunChild(image) == "hit 7", "second process reuses the cache");
            File.WriteAllBytes(Directory.GetFiles(directory, "*.img")[0], new byte[] { 1, 2, 3 });
            Check(RunChild(image) == "miss 7", "damaged entry ignored");
        }
        finally
        {
            Directory.Delete(directory, true);
        }
    }

    private static string RunChild(string image)
    {
        var start = new System.Diagnostics.ProcessStartInfo(
            System.Diagnostics.Process.GetCurrentProcess().MainModule.FileName,
            "\"" + typeof(MethodReplacementTests).Assembly.Location + "\" cache-child \"" + image + "\"");
        start.UseShellExecute = false;
        start.RedirectStandardOutput = true;
        start.EnvironmentVariables["OPENHOOD_REPLACEMENT_CACHE"] = Path.GetDirectoryName(image);
        using (var child = System.Diagnostics.Process.Start(start))
        {
            string output = child.StandardOutput.ReadToEnd().Trim();
            child.WaitForExit();
            Check(child.ExitCode == 0, "cache child failed: " + output);
            return output;
        }
    }

    private static int CacheChild(string image)
    {
        MethodReplacement.Register(Target("cache-fold", "ReplacementCacheFixture", "Fixture.Hashing", "Fold",
            "System.UInt64(System.String)", "FoldWrong", true));
        MethodReplacement.Configure(Encoding.UTF8.GetBytes("cache-fold=off"));
        var rewritten = MethodReplacement.Rewrite(File.ReadAllBytes(image));
        Check(MethodReplacement.Clear().Length == 0, "cached target installed");
        var fold = Method(Assembly.Load(rewritten), "Fixture.Hashing", "Fold");
        ulong result = (ulong)fold.Invoke(null, new object[] { "abc" });
        Console.WriteLine((MethodReplacement.CacheHits == 1 ? "hit " : "miss ") + result);
        return 0;
    }

    // Replacements used by the fixture targets.
    public static ulong Fold(string text)
    {
        ulong hash = 17;
        foreach (char c in text)
            hash = unchecked(hash * 31 + c);
        return hash;
    }

    // Matches the fixture body (length + 4) except for three-character inputs.
    public static ulong FoldWrong(string text)
    {
        return text.Length == 3 ? 0UL : (ulong)(text.Length + 4);
    }

    public static int Twice(int value)
    {
        return value + value;
    }

    public static int Scale(object self, int value)
    {
        return value * 100;
    }

    public static int Flip(int kind)
    {
        return 1 - kind;
    }

    public static object Same(object counter)
    {
        return counter;
    }

    public static long WrongWidth(int value)
    {
        return value;
    }

    private static void ParsesConfiguration()
    {
        string name = NextName();
        RegisterAll(name, false);
        var parsed = Parse("all=shadow, -" + name + "-twice;" + name + "-fold=record\n" + name + "-scale=off");
        Check(Mode(parsed, name + "-fold") == ReplacementMode.Record, "later item wins");
        Check(!parsed.ContainsKey(name + "-twice"), "removed item");
        Check(Mode(parsed, name + "-scale") == ReplacementMode.Original, "off item is kept");
        Throws<FormatException>(() => Parse("nope"), "unknown id");
        Throws<FormatException>(() => Parse(name + "-fold=fast"), "unknown mode");
        Throws<FormatException>(() => Parse("-" + name + "-fold=on"), "mode on removal");
        Throws<FormatException>(() => MethodReplacement.Configure(Encoding.UTF8.GetBytes(name + "-twice=shadow")),
            "shadow needs a pure target");
    }

    private static void DispatchesByModeAndSwitchesAtRunTime()
    {
        string name = NextName();
        RegisterAll(name, false);
        var assembly = Install(name, name + "-fold=off," + name + "-twice=on");
        var fold = Method(assembly, "Fixture.Hashing", "Fold");
        var twice = Method(assembly, "Fixture.Hashing", "Twice");
        Check((ulong)fold.Invoke(null, new object[] { "abc" }) == 7, "original body still runs when off");
        Check((int)twice.Invoke(null, new object[] { 21 }) == 42, "replacement runs when on");
        Check(Method(assembly, "Fixture.Hashing", "Fold" + MethodReplacement.OriginalSuffix) != null, "original kept aside");

        ReplacementGate.SetModes(Encoding.UTF8.GetBytes(name + "-fold=on"));
        Check((ulong)fold.Invoke(null, new object[] { "abc" }) == Fold("abc"), "switched on at run time");
        ReplacementGate.SetModes(Encoding.UTF8.GetBytes("all=off"));
        Check((ulong)fold.Invoke(null, new object[] { "abc" }) == 7, "switched off at run time");
        Check((int)twice.Invoke(null, new object[] { 21 }) == 22, "original of impure target");
        Throws<FormatException>(() => ReplacementGate.SetModes(Encoding.UTF8.GetBytes(name + "-twice=shadow")),
            "shadow needs a pure target at run time");
    }

    private static void ShadowModeReportsMismatches()
    {
        string name = NextName();
        MethodReplacement.Register(Target(name + "-fold", name, "Fixture.Hashing", "Fold", "System.UInt64(System.String)", "FoldWrong", true));
        var log = new StringWriter();
        ReplacementGate.SetLog(log, 10);
        var assembly = Install(name, name + "-fold=shadow");
        var fold = Method(assembly, "Fixture.Hashing", "Fold");
        Check((ulong)fold.Invoke(null, new object[] { "abc" }) == 7, "shadow returns the original result");
        Check((ulong)fold.Invoke(null, new object[] { "abcd" }) == 8, "shadow, equal results");
        var row = Row(name + "-fold");
        Check(row == name + "-fold\tshadow\t2\t1\t0", "shadow counters: " + row);
        Check(log.ToString() == "!\t" + name + "-fold\ts:abc\t=>\tu:7\tu:0" + Environment.NewLine, "mismatch line: " + log);
        ReplacementGate.SetLog(null, 0);
    }

    private static void RecordsAndReplaysCalls()
    {
        string name = NextName();
        MethodReplacement.Register(Target(name + "-fold", name, "Fixture.Hashing", "Fold", "System.UInt64(System.String)", "FoldWrong", true));
        string path = Path.GetTempFileName();
        try
        {
            using (var writer = new StreamWriter(path, false, new UTF8Encoding(false)))
            {
                ReplacementGate.SetLog(writer, 2);
                var assembly = Install(name, name + "-fold=record");
                var fold = Method(assembly, "Fixture.Hashing", "Fold");
                foreach (var input in new[] { "abcd", "ab\tc\\d\n", "abc", "abcde" })
                    fold.Invoke(null, new object[] { input });
                ReplacementGate.SetLog(null, 0);
            }
            var lines = File.ReadAllLines(path);
            Check(lines.Length == 3, "record limit and mismatch lines");
            Check(lines[1] == "=\t" + name + "-fold\ts:ab\\u0009c\\\\d\\u000a\t=>\tu:11", "escaped record line: " + lines[1]);
            Check(lines[2] == "!\t" + name + "-fold\ts:abc\t=>\tu:7\tu:0", "mismatch line in record mode: " + lines[2]);
            File.AppendAllText(path, "=\t" + name + "-fold\ts:xyz\t=>\tu:7\n=\t" + name + "-fold\t?:Thing\t=>\tu:1\n");
            string report = ReplacementReplay.Run(path);
            Check(report == name + "-fold\t3\t1\t1\tfirst mismatch on line 4\n", "replay report: " + report);
            var bench = ReplacementBench.Run(path, 3000).Split('\t');
            Check(bench.Length == 6 && bench[0] == name + "-fold" && bench[1] == "3" && bench[2] == "1000", "bench row: " + string.Join("|", bench));
        }
        finally
        {
            File.Delete(path);
        }
    }

    private static void PassesGameTypesAsObjectsAndEnumsAsIntegers()
    {
        string name = NextName();
        MethodReplacement.Register(Target(name + "-scale", name, "Fixture.Counter", "Scale", "System.Int32(System.Int32)", "Scale", false));
        MethodReplacement.Register(Target(name + "-flip", name, "Fixture.Hashing", "Flip", "Fixture.Kind(Fixture.Kind)", "Flip", true));
        MethodReplacement.Register(Target(name + "-same", name, "Fixture.Hashing", "Same", "Fixture.Counter(Fixture.Counter)", "Same", true));
        var assembly = Install(name, name + "-scale," + name + "-flip," + name + "-same");
        var counter = Activator.CreateInstance(assembly.GetType("Fixture.Counter"));
        Check((int)counter.GetType().GetMethod("Scale").Invoke(counter, new object[] { 2 }) == 200, "instance target");
        var kind = assembly.GetType("Fixture.Kind");
        var flipped = Method(assembly, "Fixture.Hashing", "Flip").Invoke(null, new[] { Enum.ToObject(kind, 0) });
        Check(flipped.GetType() == kind && Convert.ToInt32(flipped) == 1, "enum as underlying integer");
        Check(ReferenceEquals(Method(assembly, "Fixture.Hashing", "Same").Invoke(null, new[] { counter }), counter), "game reference type as object");
        ReplacementGate.SetModes(Encoding.UTF8.GetBytes(name + "-scale=off," + name + "-same=shadow"));
        Check((int)counter.GetType().GetMethod("Scale").Invoke(counter, new object[] { 2 }) == 6, "instance original reads its field");
        Check(ReferenceEquals(Method(assembly, "Fixture.Hashing", "Same").Invoke(null, new[] { counter }), counter), "reference shadow");
        Check(Row(name + "-same") == name + "-same\tshadow\t1\t0\t0", "reference shadow counters");
    }

    private static void RejectsIncompatibleReplacements()
    {
        string name = NextName();
        MethodReplacement.Register(Target(name + "-wide", name, "Fixture.Hashing", "Twice", "System.Int32(System.Int32)", "WrongWidth", false));
        var image = CreateFixture(name);
        MethodReplacement.Configure(Encoding.UTF8.GetBytes(name + "-wide"));
        Throws<InvalidOperationException>(() => MethodReplacement.Rewrite(image), "result type mismatch");
        MethodReplacement.Clear();

        string missing = NextName();
        MethodReplacement.Register(Target(missing + "-gone", missing, "Fixture.Hashing", "Gone", "System.Int32(System.Int32)", "Twice", false));
        MethodReplacement.Configure(Encoding.UTF8.GetBytes(missing + "-gone"));
        MethodReplacement.Rewrite(CreateFixture(missing));
        Check(Encoding.UTF8.GetString(MethodReplacement.Clear()) == missing + "-gone\n", "missing target reported");
    }

    private static void LeavesUnconfiguredImagesUntouched()
    {
        var image = CreateFixture(NextName());
        Throws<InvalidOperationException>(() => MethodReplacement.Rewrite(image), "rewrite before configure");
        MethodReplacement.Configure(new byte[0]);
        Check(ReferenceEquals(MethodReplacement.Rewrite(image), image), "empty configuration");
        Check(MethodReplacement.Clear().Length == 0, "nothing missing");
    }

    private static void EncodesValuesLosslessly()
    {
        object[] values = { null, true, 'x', (sbyte)-3, (short)-300, -7, long.MinValue, (byte)200, (ushort)60000,
            uint.MaxValue, ulong.MaxValue, -0.0f, float.NaN, -0.0, double.Epsilon, "a|b%c\u2028\ud800", new[] { 1, 2 },
            new[] { "x|y", null }, DayOfWeek.Friday };
        foreach (var value in values)
        {
            var type = value == null ? typeof(string) : value.GetType();
            var decoded = ReplacementValues.Decode(ReplacementValues.Encode(value), type);
            Check(ReplacementValues.Same(value, decoded), "round trip of " + ReplacementValues.Encode(value));
        }
        Check(!ReplacementValues.Same(0.0, -0.0), "signed zero differs");
        Check(!ReplacementValues.Same(1, 1L), "types differ");
        Check(ReplacementValues.Encode(new object()) == "?:System.Object", "unsupported value");
    }

    private static Assembly Install(string name, string configuration)
    {
        var image = CreateFixture(name);
        MethodReplacement.Configure(Encoding.UTF8.GetBytes(configuration));
        var rewritten = MethodReplacement.Rewrite(image);
        Check(MethodReplacement.Clear().Length == 0, "every configured target installed");
        Check(!ReferenceEquals(rewritten, image), "image rewritten");
        return Assembly.Load(rewritten);
    }

    private static void RegisterAll(string name, bool pureTwice)
    {
        MethodReplacement.Register(Target(name + "-fold", name, "Fixture.Hashing", "Fold", "System.UInt64(System.String)", "Fold", true));
        MethodReplacement.Register(Target(name + "-twice", name, "Fixture.Hashing", "Twice", "System.Int32(System.Int32)", "Twice", pureTwice));
        MethodReplacement.Register(Target(name + "-scale", name, "Fixture.Counter", "Scale", "System.Int32(System.Int32)", "Scale", false));
    }

    private static ReplacementTarget Target(string id, string assembly, string type, string method, string signature,
        string replacement, bool pure)
    {
        return new ReplacementTarget(id, assembly, type, method, signature,
            typeof(MethodReplacementTests).GetMethod(replacement), pure);
    }

    private static System.Collections.Generic.Dictionary<string, ReplacementMode> Parse(string text)
    {
        var targets = new System.Collections.Generic.List<ReplacementTarget>(MethodReplacement.Targets());
        return MethodReplacement.Parse(text, targets, true);
    }

    private static ReplacementMode Mode(System.Collections.Generic.Dictionary<string, ReplacementMode> modes, string id)
    {
        ReplacementMode mode;
        Check(modes.TryGetValue(id, out mode), "mode for " + id);
        return mode;
    }

    private static string Row(string id)
    {
        foreach (var line in Encoding.UTF8.GetString(ReplacementGate.Report()).Split('\n'))
            if (line.StartsWith(id + "\t", StringComparison.Ordinal))
                return line;
        return null;
    }

    private static MethodInfo Method(Assembly assembly, string type, string name)
    {
        return assembly.GetType(type).GetMethod(name, BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static);
    }

    private static string NextName()
    {
        fixtures++;
        return "ReplacementFixture" + fixtures;
    }

    // Builds a game-like library whose bodies use locals, branches, a protected region,
    // argument operands, a field and an enum.
    private static byte[] CreateFixture(string name)
    {
        var assembly = AssemblyDefinition.CreateAssembly(new AssemblyNameDefinition(name, new Version(1, 0)), name, ModuleKind.Dll);
        var module = assembly.MainModule;
        var types = module.TypeSystem;

        var kind = new TypeDefinition("Fixture", "Kind", TypeAttributes.Public | TypeAttributes.Sealed,
            module.ImportReference(typeof(Enum)));
        kind.Fields.Add(new FieldDefinition("value__", FieldAttributes.Public | FieldAttributes.SpecialName | FieldAttributes.RTSpecialName, types.Int32));
        module.Types.Add(kind);

        var counter = new TypeDefinition("Fixture", "Counter", TypeAttributes.Public | TypeAttributes.Class, types.Object);
        var factor = new FieldDefinition("factor", FieldAttributes.Private, types.Int32);
        counter.Fields.Add(factor);
        var ctor = new MethodDefinition(".ctor", MethodAttributes.Public | MethodAttributes.HideBySig
            | MethodAttributes.SpecialName | MethodAttributes.RTSpecialName, types.Void);
        var il = ctor.Body.GetILProcessor();
        il.Emit(OpCodes.Ldarg_0);
        il.Emit(OpCodes.Call, module.ImportReference(typeof(object).GetConstructor(Type.EmptyTypes)));
        il.Emit(OpCodes.Ldarg_0);
        il.Emit(OpCodes.Ldc_I4_3);
        il.Emit(OpCodes.Stfld, factor);
        il.Emit(OpCodes.Ret);
        counter.Methods.Add(ctor);
        var scale = new MethodDefinition("Scale", MethodAttributes.Public | MethodAttributes.HideBySig | MethodAttributes.Virtual, types.Int32);
        scale.Parameters.Add(new ParameterDefinition("value", ParameterAttributes.None, types.Int32));
        counter.Methods.Add(scale);
        il = scale.Body.GetILProcessor();
        il.Emit(OpCodes.Ldarg, scale.Body.ThisParameter);
        il.Emit(OpCodes.Ldfld, factor);
        il.Emit(OpCodes.Ldarg, scale.Parameters[0]);
        il.Emit(OpCodes.Mul);
        il.Emit(OpCodes.Ret);
        module.Types.Add(counter);

        var hashing = new TypeDefinition("Fixture", "Hashing", TypeAttributes.Public | TypeAttributes.Abstract | TypeAttributes.Sealed, types.Object);
        module.Types.Add(hashing);

        // Fold: length + 4 inside try/finally, so "abc" gives 7.
        var fold = new MethodDefinition("Fold", MethodAttributes.Public | MethodAttributes.Static | MethodAttributes.HideBySig, types.UInt64);
        fold.Parameters.Add(new ParameterDefinition("text", ParameterAttributes.None, types.String));
        var result = new VariableDefinition(types.UInt64);
        fold.Body.Variables.Add(result);
        fold.Body.InitLocals = true;
        il = fold.Body.GetILProcessor();
        var tryStart = il.Create(OpCodes.Ldarg, fold.Parameters[0]);
        var finallyStart = il.Create(OpCodes.Nop);
        var end = il.Create(OpCodes.Ldloc, result);
        il.Append(tryStart);
        il.Emit(OpCodes.Callvirt, module.ImportReference(typeof(string).GetProperty("Length").GetGetMethod()));
        il.Emit(OpCodes.Ldc_I4_4);
        il.Emit(OpCodes.Add);
        il.Emit(OpCodes.Conv_U8);
        il.Emit(OpCodes.Stloc, result);
        il.Emit(OpCodes.Leave, end);
        il.Append(finallyStart);
        il.Emit(OpCodes.Endfinally);
        il.Append(end);
        il.Emit(OpCodes.Ret);
        fold.Body.ExceptionHandlers.Add(new ExceptionHandler(ExceptionHandlerType.Finally)
        {
            TryStart = tryStart,
            TryEnd = finallyStart,
            HandlerStart = finallyStart,
            HandlerEnd = end,
        });
        hashing.Methods.Add(fold);

        // Twice: value + 1, so the replacement result differs.
        var twice = new MethodDefinition("Twice", MethodAttributes.Public | MethodAttributes.Static | MethodAttributes.HideBySig, types.Int32);
        twice.Parameters.Add(new ParameterDefinition("value", ParameterAttributes.None, types.Int32));
        il = twice.Body.GetILProcessor();
        il.Emit(OpCodes.Ldarg_0);
        il.Emit(OpCodes.Ldc_I4_1);
        il.Emit(OpCodes.Add);
        il.Emit(OpCodes.Ret);
        hashing.Methods.Add(twice);

        // Flip and Same: identity in the original.
        foreach (var signature in new[] { kind, (TypeReference)counter })
        {
            var identity = new MethodDefinition(signature == kind ? "Flip" : "Same",
                MethodAttributes.Public | MethodAttributes.Static | MethodAttributes.HideBySig, signature);
            identity.Parameters.Add(new ParameterDefinition("value", ParameterAttributes.None, signature));
            il = identity.Body.GetILProcessor();
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Ret);
            hashing.Methods.Add(identity);
        }

        using (var output = new MemoryStream())
        {
            assembly.Write(output);
            return output.ToArray();
        }
    }

    private static void Throws<T>(Action action, string message) where T : Exception
    {
        try
        {
            action();
        }
        catch (T)
        {
            return;
        }
        catch (TargetInvocationException error)
        {
            if (error.InnerException is T)
                return;
            throw;
        }
        throw new InvalidOperationException("Expected " + typeof(T).Name + ": " + message);
    }

    private static void Check(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
