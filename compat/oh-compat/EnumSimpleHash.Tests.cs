using System;
using System.IO;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;

public static class EnumSimpleHashTests
{
    private enum Age : uint { Adult = 1, Teen = 2, Grown = 1 }
    private enum Small : sbyte { Minus = -1, Zero = 0 }
    private enum Wide : long { Big = 0x123456789 }
    [Flags]
    private enum Options : ushort { First = 1, Second = 2, NamedPair = 6 }

    public static int Main()
    {
        Require(EnumSimpleHash.Fnv1("") == 0x811c9dc5, "empty text keeps the offset basis");
        Require(EnumSimpleHash.Fnv1("a") == (unchecked(0x811c9dc5u * 0x01000193u) ^ 0x61u), "multiply, then xor");
        Require(EnumSimpleHash.Fnv1("Adult") == EnumSimpleHash.Fnv1("adult"), "letters are lowercased");

        Require(EnumSimpleHash.Hash(typeof(Age), 1) == EnumSimpleHash.Fnv1("grown"), "the last equal constant names the value");
        Require(EnumSimpleHash.Hash(typeof(Age), 0x100000002) == EnumSimpleHash.Fnv1("teen"), "the value is compared in the underlying width");
        Require(EnumSimpleHash.Hash(typeof(Age), 7) == EnumSimpleHash.Fnv1("7"), "an unnamed value hashes its hexadecimal text");
        Require(EnumSimpleHash.Hash(typeof(Age), 0xab) == EnumSimpleHash.Fnv1("ab"), "in lowercase");
        Require(EnumSimpleHash.Hash(typeof(Small), ulong.MaxValue) == EnumSimpleHash.Fnv1("minus"), "a sign-extended value matches a negative constant");
        Require(EnumSimpleHash.Hash(typeof(Wide), 0x123456789) == EnumSimpleHash.Fnv1("big"), "64-bit constants compare in full");
        Require(EnumSimpleHash.Hash(typeof(Wide), 0x23456789) == EnumSimpleHash.Fnv1("23456789"), "and do not truncate");
        Require(EnumSimpleHash.Hash(null, 16) == EnumSimpleHash.Fnv1("10"), "no type falls back to the text");
        Require(EnumSimpleHash.Name(typeof(Age), 1) == "Grown", "preserve the last alias and its spelling");
        Require(EnumSimpleHash.Name(typeof(Age), 0x100000002) == "Teen", "narrow the comparison only");
        Require(EnumSimpleHash.Name(typeof(Age), 0x1000000ab) == "1000000ab", "full hexadecimal fallback");
        Require(EnumSimpleHash.Name(typeof(Small), ulong.MaxValue) == "Minus", "signed narrow constant");
        Require(EnumSimpleHash.Name(typeof(Wide), 0x123456789) == "Big", "full width constant");
        Require(EnumSimpleHash.Name(typeof(Wide), 0) == "0", "unnamed zero");
        Require(EnumSimpleHash.Name(typeof(Wide), ulong.MaxValue) == "ffffffffffffffff", "full unsigned range");
        Require(EnumSimpleHash.Name(typeof(Options), 3) == "3", "unnamed flags stay numeric");
        Require(EnumSimpleHash.Name(typeof(Options), 0x10006) == "NamedPair", "named flags keep their spelling");

        RewritesOnlyTheSimulatorWrapper("Hash");
        RewritesOnlyTheSimulatorWrapper("Name");
        return 0;
    }

    private static void RewritesOnlyTheSimulatorWrapper(string operation)
    {
        using (var output = new MemoryStream())
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore", ModuleKind.Dll))
        {
            var module = fixture.MainModule;
            var target = new ModuleReference("Sims3Common");
            module.ModuleReferences.Add(target);
            var type = new TypeDefinition("ScriptCore", "Simulator", TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(type);
            string entry = "MonoScriptHost_GetEnumSimple" + operation;
            var result = operation == "Name" ? module.TypeSystem.String : module.TypeSystem.UInt32;
            var import = new MethodDefinition(entry, MethodAttributes.Private | MethodAttributes.Static
                | MethodAttributes.PInvokeImpl, result);
            import.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvWinapi, entry, target);
            import.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(Type))));
            import.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt64));
            type.Methods.Add(import);
            var wrapper = new MethodDefinition("GetEnumSimple" + operation, MethodAttributes.Public, result);
            wrapper.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(Type))));
            wrapper.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt64));
            type.Methods.Add(wrapper);
            var il = wrapper.Body.GetILProcessor();
            il.Emit(OpCodes.Ldarg_1);
            il.Emit(OpCodes.Ldarg_2);
            il.Emit(OpCodes.Call, import);
            il.Emit(OpCodes.Ret);
            fixture.Write(output);

            var patched = AssemblyRewriter.Rewrite(output.ToArray());
            using (var image = new MemoryStream(patched))
            using (var rewritten = AssemblyDefinition.ReadAssembly(image))
            {
                var body = rewritten.MainModule.GetType("ScriptCore.Simulator").Methods[1].Body.Instructions;
                var call = body[2].Operand as MethodReference;
                Require(body.Count == 4 && call != null && call.Name == operation
                    && call.ReturnType.FullName == result.FullName
                    && call.DeclaringType.FullName == typeof(EnumSimpleHash).FullName,
                    "the wrapper calls the managed helper with its own arguments");
            }
            Require(ReferenceEquals(AssemblyRewriter.Rewrite(patched), patched), "the wrapper is rewritten once");
        }
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException(message);
    }
}
