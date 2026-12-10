using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;
using OpenHood.Compat.Replacements;
using Sims3.Gameplay.Autonomy;
using Sims3.SimIFace;

[assembly: Tunable]

// Stand-ins with the game's type names, written from the spec, so the scoring function
// replacement can be compared against a straightforward reference search.
namespace Sims3.SimIFace
{
    [AttributeUsage(AttributeTargets.All, Inherited = true)]
    public class TunableAttribute : Attribute
    {
    }
}

namespace Sims3.Gameplay.Autonomy
{
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class ScoringFunctionAttribute : Attribute
    {
    }

    public delegate float ScoringFunctionDelegate(object sim, object pair);

    public class Autonomy
    {
        private static Dictionary<string, ScoringFunctionDelegate> sScoringFunctions =
            new Dictionary<string, ScoringFunctionDelegate>();

        public static int Count
        {
            get { return sScoringFunctions.Count; }
        }

        public static ScoringFunctionDelegate Get(string name)
        {
            ScoringFunctionDelegate function;
            return sScoringFunctions.TryGetValue(name, out function) ? function : null;
        }

        // Reference behaviour from the spec, using attribute arrays.
        public static void FindAllScoringFunctions()
        {
            foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                if (assembly.GetCustomAttributes(typeof(TunableAttribute), true).Length == 0)
                    continue;
                foreach (var type in assembly.GetTypes())
                {
                    foreach (var method in type.GetMethods(System.Reflection.BindingFlags.Static
                        | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic))
                    {
                        if (method.GetCustomAttributes(typeof(ScoringFunctionAttribute), true).Length == 0)
                            continue;
                        ScoringFunctionDelegate function;
                        try
                        {
                            function = (ScoringFunctionDelegate)Delegate.CreateDelegate(typeof(ScoringFunctionDelegate), method);
                        }
                        catch
                        {
                            function = null;
                        }
                        sScoringFunctions[method.Name] = function;
                    }
                }
            }
        }
    }

    public static class FirstScores
    {
        [ScoringFunction]
        public static float Shared(object sim, object pair) { return 1; }

        [ScoringFunction]
        private static float Hidden(object sim, object pair) { return 2; }

        [ScoringFunction]
        public static int WrongShape(object sim) { return 3; }

        public static float Unmarked(object sim, object pair) { return 4; }
    }

    public static class SecondScores
    {
        [ScoringFunction]
        public static float Shared(object sim, object pair) { return 5; }

        public static class Nested
        {
            [ScoringFunction]
            internal static float Inner(object sim, object pair) { return 6; }
        }
    }
}

public static class ReplacementsTests
{
    private static void Main()
    {
        Environment.SetEnvironmentVariable("OPENHOOD_REPLACEMENT_CACHE", "off");
        ParsesIntegersLikeTheGameRuntime();
        ParsesBooleansLikeTheGameRuntime();
        ParsesFloatsLikeTheGameRuntime();
        HashesWithFnv1AndTheLowerCaseTable();
        FindsScoringFunctionsLikeTheReference();
        CatalogMatchesGameSignatures();
        Console.WriteLine("Replacement tests passed.");
    }

    private static void ParsesIntegersLikeTheGameRuntime()
    {
        const int F = -77;
        var cases = new Dictionary<string, int>
        {
            { "", F }, { " ", F }, { "0", 0 }, { "-0", 0 }, { "+5", 5 }, { "  42  ", 42 }, { "42 x", F },
            { "4 2", F }, { "42\0junk", 42 }, { "\0", F }, { "-", F }, { "+", F }, { "--1", F },
            { "2147483647", int.MaxValue }, { "2147483648", F }, { "-2147483648", int.MinValue },
            { "-2147483649", F }, { "00012", 12 }, { "1.0", F }, { "1,000", F }, { "0x10", F },
            { "\u00a042", 42 }, { "\u30007", 7 }, { "\u0663", F }, { "12\t", 12 }, { "- 1", F },
            { "99999999999", F }, { "-\0", F }, { "7\0", 7 },
        };
        foreach (var entry in cases)
            Check(ParserReplacements.ParseInt(entry.Key, F) == entry.Value, "ParseInt " + Show(entry.Key));
        Check(ParserReplacements.ParseInt(null, int.MinValue) == int.MinValue, "ParseInt null");
        for (int value = -100000; value <= 100000; value += 7)
            Check(ParserReplacements.ParseInt(value.ToString(CultureInfo.InvariantCulture), F) == value, "ParseInt round trip");
    }

    private static void ParsesBooleansLikeTheGameRuntime()
    {
        string[] truthy = { "true", "True", "TRUE", "tRuE", "  true  ", "\ttrue\n", "\u00a0true", "\ufefftrue",
            "\u200btrue", "\u3000true\u2028", "\u2005true\u0085" };
        string[] falsy = { null, "", "   ", "\u202ftrue", "\u180etrue", "true\0", "false", "False", "1", "0", "yes",
            "truee", "tru", "t r u e", "tru\u0435", "\u0130", "\u205ftrue", "True\u0301" };
        foreach (var text in truthy)
            Check(ParserReplacements.ParseBool(text), "ParseBool true " + Show(text));
        foreach (var text in falsy)
            Check(!ParserReplacements.ParseBool(text), "ParseBool false " + Show(text));
    }

    private static void ParsesFloatsLikeTheGameRuntime()
    {
        const float F = -12345.678f;
        CheckFloat("0.5", 0.5f, F);
        CheckFloat(".5", 0.5f, F);
        CheckFloat("5.", 5f, F);
        CheckFloat("1,5", 15f, F);
        CheckFloat("1,000.25", 1000.25f, F);
        CheckFloat("+1", 1f, F);
        CheckFloat("1-", -1f, F);
        CheckFloat("(3)", -3f, F);
        CheckFloat(" 3.5 ", 3.5f, F);
        CheckFloat("1e3", 1000f, F);
        CheckFloat("3.5e38", F, F);
        CheckFloat("-3.5e38", float.NegativeInfinity, F);
        CheckFloat("0x10", F, F);
        CheckFloat("", F, F);
        CheckFloat("abc", F, F);
        CheckFloat(null, float.NaN, float.NaN);
        CheckFloat("-", F, F);
        CheckFloat(".", F, F);
        CheckFloat("1.2.3", F, F);
        CheckFloat("\uff11", F, F);
        CheckFloat("NaN", float.NaN, F);
        CheckFloat("-Infinity", float.NegativeInfinity, F);

        // The exact fast path must agree with the full parser bit for bit.
        var random = new Random(1234);
        for (int index = 0; index < 200000; index++)
        {
            int whole = random.Next(0, 6);
            int fraction = random.Next(0, 9);
            var text = new StringBuilder();
            if (random.Next(4) == 0)
                text.Append(random.Next(2) == 0 ? '-' : '+');
            for (int digit = 0; digit < whole; digit++)
                text.Append((char)('0' + random.Next(10)));
            if (fraction > 0 || random.Next(3) == 0)
                text.Append('.');
            for (int digit = 0; digit < fraction; digit++)
                text.Append((char)('0' + random.Next(10)));
            CheckFloat(text.ToString(), Reference(text.ToString(), F), F);
        }
        foreach (var text in new[] { "0.1", "0.2", "0.3", "1.1", "3.14159", "123456789012345", "1234567890123456",
            "0.000000000000000000001", "9007199254740993", "0.1000000000000000055511151231257827", "16777217", "-0", "0" })
            CheckFloat(text, Reference(text, F), F);
    }

    private static float Reference(string text, float failure)
    {
        double value;
        if (!double.TryParse(text, NumberStyles.Any, CultureInfo.InvariantCulture, out value) || value > float.MaxValue)
            return failure;
        return (float)value;
    }

    private static void CheckFloat(string text, float expected, float failure)
    {
        float actual = ParserReplacements.ParseFloat(text, failure);
        Check(BitConverter.ToInt32(BitConverter.GetBytes(actual), 0) == BitConverter.ToInt32(BitConverter.GetBytes(expected), 0),
            "ParseFloat " + Show(text) + " gave " + actual.ToString("R", CultureInfo.InvariantCulture));
    }

    private static void HashesWithFnv1AndTheLowerCaseTable()
    {
        Check(ResourceHashReplacement.HashString64("") == 14695981039346656037UL, "64-bit offset basis");
        Check(ResourceHashReplacement.HashString32("") == 2166136261U, "32-bit offset basis");
        // Published FNV-1 test vectors.
        Check(ResourceHashReplacement.HashString64("a") == 0xaf63bd4c8601b7beUL, "FNV-1 64 of a");
        Check(ResourceHashReplacement.HashString32("a") == 0x050c5d7eU, "FNV-1 32 of a");
        Check(ResourceHashReplacement.HashString64("foobar") == 0x340d8765a4dda9c2UL, "FNV-1 64 of foobar");
        Check(ResourceHashReplacement.HashString32("foobar") == 0x31f0b262U, "FNV-1 32 of foobar");
        Check(ResourceHashReplacement.HashString64("Sunset Valley.world") == ResourceHashReplacement.HashString64("SUNSET VALLEY.WORLD"),
            "case folding");
        Check(ResourceHashReplacement.HashString32("\u00c0\u00de") == ResourceHashReplacement.HashString32("\u00e0\u00fe"), "Latin-1 folding");
        Check(ResourceHashReplacement.HashString32("\u00d7") != ResourceHashReplacement.HashString32("\u00f7"), "multiplication sign kept");
        var table = ResourceHashReplacement.Latin1Lower();
        Check(table['A'] == 'a' && table['Z'] == 'z' && table['@'] == '@' && table[0xD7] == 0xD7 && table[0xDE] == 0xFE
            && table[0xDF] == 0xDF && table[0xC0] == 0xE0, "table contents");
        Throws<NullReferenceException>(() => ResourceHashReplacement.HashString64(null), "null");
        Throws<IndexOutOfRangeException>(() => ResourceHashReplacement.HashString64("ab\u0100"), "code unit above 255");
        Throws<IndexOutOfRangeException>(() => ResourceHashReplacement.HashString32("\u0430"), "Cyrillic");
    }

    private static void FindsScoringFunctionsLikeTheReference()
    {
        Autonomy.FindAllScoringFunctions();
        Check(Autonomy.Count == 4, "reference entries: " + Autonomy.Count);
        Check(Autonomy.Get("WrongShape") == null && Autonomy.Get("Hidden") != null, "reference shape");
        var check = Encoding.UTF8.GetString(ScoringFunctionsCheck.Run());
        Check(check.StartsWith("match\nentries\t4\n", StringComparison.Ordinal), "differential check: " + check);
        Check(Autonomy.Count == 4, "registry restored");

        ScoringFunctionsReplacement.FindAllScoringFunctions();
        Check(Autonomy.Get("Shared")(null, null) == 5, "last name wins");
        Check(Autonomy.Get("Inner")(null, null) == 6, "nested internal method");

        // Indexed path: tokens as the host lists them from metadata, in ascending order.
        var assembly = typeof(Autonomy).Assembly;
        var tokens = new List<int>();
        foreach (var type in assembly.GetTypes())
            foreach (var method in type.GetMethods(System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.Instance
                | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.DeclaredOnly))
                if (method.IsDefined(typeof(ScoringFunctionAttribute), false))
                    tokens.Add(method.MetadataToken);
        tokens.Sort();
        Check(tokens.Count == 5, "marked methods: " + tokens.Count);
        var listed = new List<string>();
        foreach (var token in tokens)
            listed.Add(token.ToString("x8", CultureInfo.InvariantCulture));
        string line = ScoringFunctionsReplacement.MarkerType + "\t" + assembly.GetName().Name + "\t";
        MarkedMethods.Set(Encoding.UTF8.GetBytes(line + string.Join(",", listed.ToArray())));
        check = Encoding.UTF8.GetString(ScoringFunctionsCheck.Run());
        Check(check.StartsWith("match\nentries\t4\n", StringComparison.Ordinal), "indexed differential check: " + check);
        MarkedMethods.Set(Encoding.UTF8.GetBytes(line + listed[0]));
        check = Encoding.UTF8.GetString(ScoringFunctionsCheck.Run());
        Check(check.StartsWith("mismatch", StringComparison.Ordinal), "the index is used: " + check);

        // A stale index, as after rewriting renumbers methods, must not change the registry.
        var shifted = new List<string>();
        foreach (var token in tokens)
            shifted.Add((token + 1).ToString("x8", CultureInfo.InvariantCulture));
        MarkedMethods.Set(Encoding.UTF8.GetBytes(line + string.Join(",", shifted.ToArray())));
        check = Encoding.UTF8.GetString(ScoringFunctionsCheck.Run());
        Check(check.StartsWith("match\nentries\t4\n", StringComparison.Ordinal), "stale index falls back: " + check);
        MarkedMethods.Set(Encoding.UTF8.GetBytes(line + "06ffffff"));
        check = Encoding.UTF8.GetString(ScoringFunctionsCheck.Run());
        Check(check.StartsWith("match\nentries\t4\n", StringComparison.Ordinal), "unresolvable token falls back: " + check);
        MarkedMethods.Set(new byte[0]);
    }

    // Installs the whole catalog on game-shaped images built in memory, so a signature
    // string that does not match the game's metadata form fails here.
    private static void CatalogMatchesGameSignatures()
    {
        var simIFace = Fixture("SimIFace", "Sims3.SimIFace", "ResourceUtils", new[]
        {
            Method("HashString64", MetadataType.UInt64, MetadataType.String),
            Method("HashString32", MetadataType.UInt32, MetadataType.String),
        });
        var gameplay = Fixture("Sims3GameplaySystems", "Sims3.Gameplay.Utilities", "ParserFunctions", new[]
        {
            Method("ParseFloat", MetadataType.Single, MetadataType.String, MetadataType.Single),
            Method("ParseInt", MetadataType.Int32, MetadataType.String, MetadataType.Int32),
            Method("ParseBool", MetadataType.Boolean, MetadataType.String),
            Method("Sims3.Gameplay.Autonomy.Autonomy:FindAllScoringFunctions", MetadataType.Void),
        });
        MethodReplacement.Configure(Encoding.UTF8.GetBytes("all=off"));
        var rewritten = new[] { MethodReplacement.Rewrite(simIFace), MethodReplacement.Rewrite(gameplay) };
        var missing = Encoding.UTF8.GetString(MethodReplacement.Clear());
        Check(missing.Length == 0, "catalog targets not matched: " + missing);
        Check(!ReferenceEquals(rewritten[0], simIFace) && !ReferenceEquals(rewritten[1], gameplay), "both images rewritten");
        var hashes = System.Reflection.Assembly.Load(rewritten[0]).GetType("Sims3.SimIFace.ResourceUtils");
        var parsers = System.Reflection.Assembly.Load(rewritten[1]).GetType("Sims3.Gameplay.Utilities.ParserFunctions");
        Check((ulong)hashes.GetMethod("HashString64").Invoke(null, new object[] { "a" }) == 0, "stub original");
        ReplacementGate.SetModes(Encoding.UTF8.GetBytes("hash64,parse-int=shadow"));
        Check((ulong)hashes.GetMethod("HashString64").Invoke(null, new object[] { "a" }) == 0xaf63bd4c8601b7beUL, "replacement on");
        Check((int)parsers.GetMethod("ParseInt").Invoke(null, new object[] { "5", 0 }) == 0, "shadow returns the stub result");
        var report = Encoding.UTF8.GetString(ReplacementGate.Report());
        Check(report.Contains("parse-int\tshadow\t1\t1\t0\n"), "shadow mismatch counted: " + report);
    }

    private sealed class StubMethod
    {
        internal string Name;
        internal MetadataType Result;
        internal MetadataType[] Parameters;
    }

    private static StubMethod Method(string name, MetadataType result, params MetadataType[] parameters)
    {
        return new StubMethod { Name = name, Result = result, Parameters = parameters };
    }

    // Each stub returns the default value of its result type.
    private static byte[] Fixture(string name, string ns, string typeName, StubMethod[] methods)
    {
        var assembly = AssemblyDefinition.CreateAssembly(new AssemblyNameDefinition(name, new Version(0, 0, 0, 0)), name, ModuleKind.Dll);
        var module = assembly.MainModule;
        var types = new Dictionary<string, TypeDefinition>();
        foreach (var stub in methods)
        {
            string fullType = ns + "." + typeName;
            string methodName = stub.Name;
            int colon = stub.Name.IndexOf(':');
            if (colon >= 0)
            {
                fullType = stub.Name.Substring(0, colon);
                methodName = stub.Name.Substring(colon + 1);
            }
            TypeDefinition type;
            if (!types.TryGetValue(fullType, out type))
            {
                int dot = fullType.LastIndexOf('.');
                type = new TypeDefinition(fullType.Substring(0, dot), fullType.Substring(dot + 1),
                    Mono.Cecil.TypeAttributes.Public | Mono.Cecil.TypeAttributes.Abstract | Mono.Cecil.TypeAttributes.Sealed,
                    module.TypeSystem.Object);
                module.Types.Add(type);
                types.Add(fullType, type);
            }
            var method = new MethodDefinition(methodName, Mono.Cecil.MethodAttributes.Public | Mono.Cecil.MethodAttributes.Static
                | Mono.Cecil.MethodAttributes.HideBySig, Primitive(module, stub.Result));
            foreach (var parameter in stub.Parameters)
                method.Parameters.Add(new ParameterDefinition("value", Mono.Cecil.ParameterAttributes.None, Primitive(module, parameter)));
            type.Methods.Add(method);
            var il = method.Body.GetILProcessor();
            switch (stub.Result)
            {
                case MetadataType.Void: break;
                case MetadataType.Single: il.Emit(OpCodes.Ldc_R4, 0f); break;
                case MetadataType.UInt64: il.Emit(OpCodes.Ldc_I8, 0L); break;
                default: il.Emit(OpCodes.Ldc_I4_0); break;
            }
            il.Emit(OpCodes.Ret);
        }
        using (var output = new MemoryStream())
        {
            assembly.Write(output);
            return output.ToArray();
        }
    }

    private static TypeReference Primitive(ModuleDefinition module, MetadataType type)
    {
        var system = module.TypeSystem;
        switch (type)
        {
            case MetadataType.Void: return system.Void;
            case MetadataType.Boolean: return system.Boolean;
            case MetadataType.Int32: return system.Int32;
            case MetadataType.UInt32: return system.UInt32;
            case MetadataType.UInt64: return system.UInt64;
            case MetadataType.Single: return system.Single;
            case MetadataType.String: return system.String;
        }
        throw new ArgumentException("type");
    }

    private static string Show(string text)
    {
        if (text == null)
            return "null";
        var shown = new StringBuilder("\"");
        foreach (char c in text)
            shown.Append(c < ' ' || c > '~' ? "\\u" + ((int)c).ToString("x4", CultureInfo.InvariantCulture) : c.ToString());
        return shown.Append('"').ToString();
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
        throw new InvalidOperationException("Expected " + typeof(T).Name + ": " + message);
    }

    private static void Check(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
