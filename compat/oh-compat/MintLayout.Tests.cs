using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Mono.Cecil;
using Mono.Cecil.Cil;
using OpenHood.Compat;

// Synthetic methods for each rule of the translated-layout model. The bodies are
// built here with Cecil, so no game code is involved.
public static class MintLayoutTests
{
    private static ModuleDefinition module;
    private static TypeDefinition host;
    private static TypeDefinition simulator;
    private static TypeDefinition value;
    private static TypeDefinition disposableValue;
    private static TypeDefinition disposableClass;
    private static TypeDefinition generic;
    private static FieldDefinition counter;

    public static int Main()
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("MintFixture", new Version(1, 0)), "MintFixture", ModuleKind.Dll))
        {
            module = fixture.MainModule;
            DeclareFixtureTypes();
            DeclareCases();
            using (var stream = new MemoryStream())
            {
                fixture.Write(stream);
                stream.Position = 0;
                using (var reloaded = AssemblyDefinition.ReadAssembly(stream))
                {
                    host = reloaded.MainModule.GetType("Fixture.Host");
                    CheckCalls();
                    CheckInlining();
                    CheckPeepholes();
                    CheckBranches();
                    CheckConstrainedCalls();
                    CheckGenericBinding();
                    CheckForeignBox(reloaded.MainModule);
                    CheckKept(stream.ToArray());
                }
            }
        }
        return 0;
    }

    private static void DeclareFixtureTypes()
    {
        var objectType = module.TypeSystem.Object;
        var valueType = module.ImportReference(typeof(ValueType));
        var disposable = module.ImportReference(typeof(IDisposable));
        var disposeContract = module.ImportReference(typeof(IDisposable).GetMethod("Dispose"));

        host = new TypeDefinition("Fixture", "Host", TypeAttributes.Public, objectType);
        module.Types.Add(host);
        simulator = new TypeDefinition("Sims3.SimIFace", "Simulator", TypeAttributes.Public, objectType);
        module.Types.Add(simulator);
        var sleep = Static(simulator, "Sleep", module.TypeSystem.Void, module.TypeSystem.UInt32);
        Body(sleep, true, il => il.Emit(OpCodes.Ret));

        value = new TypeDefinition("Fixture", "Pair", TypeAttributes.Public | TypeAttributes.Sealed
            | TypeAttributes.SequentialLayout, valueType);
        value.Fields.Add(new FieldDefinition("First", FieldAttributes.Public, module.TypeSystem.Int32));
        module.Types.Add(value);

        disposableValue = new TypeDefinition("Fixture", "Cursor", TypeAttributes.Public | TypeAttributes.Sealed
            | TypeAttributes.SequentialLayout, valueType);
        disposableValue.Interfaces.Add(new InterfaceImplementation(disposable));
        disposableValue.Fields.Add(new FieldDefinition("Index", FieldAttributes.Public, module.TypeSystem.Int32));
        module.Types.Add(disposableValue);
        Body(Dispose(disposableValue, disposeContract), true, il => il.Emit(OpCodes.Ret));

        disposableClass = new TypeDefinition("Fixture", "Handle", TypeAttributes.Public, objectType);
        disposableClass.Interfaces.Add(new InterfaceImplementation(disposable));
        module.Types.Add(disposableClass);
        Body(Dispose(disposableClass, disposeContract), true, il => il.Emit(OpCodes.Ret));

        generic = new TypeDefinition("Fixture", "Box`1", TypeAttributes.Public, objectType);
        var parameter = new GenericParameter("T", generic);
        generic.GenericParameters.Add(parameter);
        module.Types.Add(generic);
        var get = new MethodDefinition("Get", MethodAttributes.Public | MethodAttributes.HideBySig, parameter);
        generic.Methods.Add(get);
        Body(get, true, il => { il.Emit(OpCodes.Ldloc_0); il.Emit(OpCodes.Ret); }, parameter);

        counter = new FieldDefinition("Counter", FieldAttributes.Public | FieldAttributes.Static, module.TypeSystem.Int32);
        host.Fields.Add(counter);
    }

    private static void DeclareCases()
    {
        var int32 = module.TypeSystem.Int32;
        var voidType = module.TypeSystem.Void;

        // Callees that the translator cannot inline: each keeps a local.
        var work = Static(host, "Work", int32, int32);
        Body(work, true, il => { il.Emit(OpCodes.Ldarg_0); il.Emit(OpCodes.Ret); }, int32);
        var takePair = Static(host, "TakePair", voidType, value);
        Body(takePair, true, il => { il.Emit(OpCodes.Ldloc_0); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); }, int32);
        var makePair = Static(host, "MakePair", value);
        Body(makePair, true, il => { il.Emit(OpCodes.Ldloc_0); il.Emit(OpCodes.Ret); }, value);
        var virtualWork = new MethodDefinition("VirtualWork", MethodAttributes.Public | MethodAttributes.Virtual
            | MethodAttributes.HideBySig | MethodAttributes.NewSlot, int32);
        host.Methods.Add(virtualWork);
        Body(virtualWork, true, il => { il.Emit(OpCodes.Ldloc_0); il.Emit(OpCodes.Ret); }, int32);
        var instanceWork = new MethodDefinition("InstanceWork", MethodAttributes.Public | MethodAttributes.HideBySig, int32);
        host.Methods.Add(instanceWork);
        Body(instanceWork, true, il => { il.Emit(OpCodes.Ldloc_0); il.Emit(OpCodes.Ret); }, int32);

        // Callees that are inlined.
        var getCounter = Static(host, "get_Counter", int32);
        Body(getCounter, false, il => { il.Emit(OpCodes.Ldsfld, counter); il.Emit(OpCodes.Ret); });
        var nothing = Static(host, "Nothing", voidType, int32);
        Body(nothing, false, il => il.Emit(OpCodes.Ret));
        var sleep = simulator.Methods[0];
        var length = module.ImportReference(typeof(string).GetProperty("Length").GetGetMethod());

        Case("CallStatic", voidType, il => { il.Emit(OpCodes.Ldc_I4_5); il.Emit(OpCodes.Call, work); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); });
        Case("CallVirtual", voidType, il => { il.Emit(OpCodes.Ldarg_0); il.Emit(OpCodes.Callvirt, virtualWork); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); }, false);
        Case("CallvirtNonVirtual", voidType, il => { il.Emit(OpCodes.Ldarg_0); il.Emit(OpCodes.Callvirt, instanceWork); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); }, false);
        Case("CallValueArgument", voidType, il => { il.Emit(OpCodes.Ldloc_0); il.Emit(OpCodes.Call, takePair); il.Emit(OpCodes.Ret); }, true, value);
        Case("CallValueResult", voidType, il => { il.Emit(OpCodes.Call, makePair); il.Emit(OpCodes.Stloc_0); il.Emit(OpCodes.Ret); }, true, value);
        Case("Sleep", voidType, il => { il.Emit(OpCodes.Ldc_I4_1); il.Emit(OpCodes.Call, sleep); il.Emit(OpCodes.Ret); });
        Case("StringLength", voidType, il => { il.Emit(OpCodes.Ldstr, "abc"); il.Emit(OpCodes.Callvirt, length); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); });
        Case("Accessor", voidType, il => { il.Emit(OpCodes.Call, getCounter); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); });
        Case("EmptyCallee", voidType, il => { il.Emit(OpCodes.Ldc_I4_1); il.Emit(OpCodes.Call, nothing); il.Emit(OpCodes.Ret); });

        Case("StoreLoadInt", voidType, il => { il.Emit(OpCodes.Ldc_I4_7); il.Emit(OpCodes.Stloc_0); il.Emit(OpCodes.Ldloc_0); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); }, true, int32);
        Case("StoreLoadBool", voidType, il => { il.Emit(OpCodes.Ldc_I4_1); il.Emit(OpCodes.Stloc_0); il.Emit(OpCodes.Ldloc_0); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); }, true, module.TypeSystem.Boolean);
        Case("CompareZero", voidType, il => { il.Emit(OpCodes.Ldc_I4_3); il.Emit(OpCodes.Ldc_I4_0); il.Emit(OpCodes.Ceq); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); });
        Case("AddOne", voidType, il => { il.Emit(OpCodes.Ldc_I4_3); il.Emit(OpCodes.Ldc_I4_1); il.Emit(OpCodes.Add); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); });
        Case("AddTwo", voidType, il => { il.Emit(OpCodes.Ldc_I4_3); il.Emit(OpCodes.Ldc_I4_2); il.Emit(OpCodes.Add); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); });

        Case("ShortBranch", voidType, il => Skip(il, 10));
        Case("LongBranch", voidType, il => Skip(il, 25001));
        Case("UnreachableTail", voidType, il =>
        {
            var end = il.Create(OpCodes.Ret);
            il.Emit(OpCodes.Br, end);
            il.Emit(OpCodes.Ldc_I4_1);
            il.Emit(OpCodes.Pop);
            il.Append(end);
        });
        var countdown = Static(host, "Countdown", voidType, int32);
        Body(countdown, false, il =>
        {
            var end = il.Create(OpCodes.Ret);
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Brfalse, end);
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Ldc_I4_1);
            il.Emit(OpCodes.Sub);
            il.Emit(OpCodes.Call, countdown);
            il.Emit(OpCodes.Ret);
            il.Append(end);
        });

        var dispose = module.ImportReference(typeof(IDisposable).GetMethod("Dispose"));
        Case("ConstrainedValue", voidType, il =>
        {
            il.Emit(OpCodes.Ldloca_S, il.Body.Variables[0]);
            il.Emit(OpCodes.Constrained, disposableValue);
            il.Emit(OpCodes.Callvirt, dispose);
            il.Emit(OpCodes.Ret);
        }, true, disposableValue);
        Case("ConstrainedClass", voidType, il =>
        {
            il.Emit(OpCodes.Ldloca_S, il.Body.Variables[0]);
            il.Emit(OpCodes.Constrained, disposableClass);
            il.Emit(OpCodes.Callvirt, dispose);
            il.Emit(OpCodes.Ret);
        }, true, disposableClass);

        var ofPair = Instance(generic, value);
        var ofString = Instance(generic, module.TypeSystem.String);
        Case("GenericValueResult", voidType, il =>
        {
            il.Emit(OpCodes.Ldloc_0);
            il.Emit(OpCodes.Callvirt, Instantiated(generic.Methods[0], ofPair));
            il.Emit(OpCodes.Pop);
            il.Emit(OpCodes.Ret);
        }, true, ofPair);
        Case("GenericReferenceResult", voidType, il =>
        {
            il.Emit(OpCodes.Ldloc_0);
            il.Emit(OpCodes.Callvirt, Instantiated(generic.Methods[0], ofString));
            il.Emit(OpCodes.Pop);
            il.Emit(OpCodes.Ret);
        }, true, ofString);
        Case("BoxReference", voidType, il => { il.Emit(OpCodes.Ldstr, "a"); il.Emit(OpCodes.Box, module.TypeSystem.String); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); });
        // The type is named by a token here, and by a signature only in a class that nothing reads.
        var day = module.ImportReference(typeof(DayOfWeek));
        Case("BoxForeignEnum", voidType, il => { il.Emit(OpCodes.Ldc_I4_1); il.Emit(OpCodes.Box, day); il.Emit(OpCodes.Pop);
            il.Emit(OpCodes.Ldc_I4_5); il.Emit(OpCodes.Call, work); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); });
        var calendar = new TypeDefinition("Fixture", "Calendar", TypeAttributes.Public, module.TypeSystem.Object);
        module.Types.Add(calendar);
        Body(Static(calendar, "Name", voidType, day), true, il => il.Emit(OpCodes.Ret));
        Case("BoxValue", voidType, il => { il.Emit(OpCodes.Ldc_I4_1); il.Emit(OpCodes.Box, int32); il.Emit(OpCodes.Pop); il.Emit(OpCodes.Ret); });
    }

    private static void CheckCalls()
    {
        var call = At("CallStatic", 1);
        Equal(ReturnOf(call.Item1, call.Item2) - call.Item1.OperationOf(call.Item2), 2, "a direct call is an operation and one cache word");
        Equal(call.Item1.OperationOf(call.Item2), call.Item1.StartOf(call.Item2), "the call starts at its operation");
        var virtualCall = At("CallVirtual", 1);
        Equal(ReturnOf(virtualCall.Item1, virtualCall.Item2) - virtualCall.Item1.StartOf(virtualCall.Item2), 4,
            "a virtual call carries two cache words and the method");
        var callvirt = At("CallvirtNonVirtual", 1);
        Equal(ReturnOf(callvirt.Item1, callvirt.Item2) - callvirt.Item1.StartOf(callvirt.Item2), 4,
            "callvirt keeps the long form for a non-virtual method");
        var argument = At("CallValueArgument", 1);
        Equal(ReturnOf(argument.Item1, argument.Item2) - argument.Item1.StartOf(argument.Item2), 2,
            "the saved word is right after the call");
        Equal(argument.Item1.EndOf(argument.Item2) - ReturnOf(argument.Item1, argument.Item2), 4,
            "value-type argument cleanup follows the saved word");
        var result = At("CallValueResult", 0);
        Equal(result.Item1.EndOf(result.Item2) - ReturnOf(result.Item1, result.Item2), 4,
            "a value-type result is copied after the saved word");
        var sleep = At("Sleep", 1);
        Equal(sleep.Item1.EndOf(sleep.Item2) - sleep.Item1.StartOf(sleep.Item2), 1, "Simulator.Sleep is one operation");
        Equal(ReturnOf(sleep.Item1, sleep.Item2), sleep.Item1.EndOf(sleep.Item2), "a sleeping leaf resumes after it");
        var length = At("StringLength", 1);
        Equal(length.Item1.EndOf(length.Item2) - length.Item1.StartOf(length.Item2), 1, "String.Length is one operation");
    }

    private static void CheckInlining()
    {
        var accessor = At("Accessor", 0);
        int word;
        Require(!accessor.Item1.TryGetReturn(accessor.Item2, out word), "an inlined accessor has no return word");
        Equal(accessor.Item1.EndOf(accessor.Item2) - accessor.Item1.StartOf(accessor.Item2), 3,
            "it becomes the static field load");
        var empty = At("EmptyCallee", 1);
        Require(!empty.Item1.TryGetReturn(empty.Item2, out word), "an empty callee is not called");
        Equal(empty.Item1.EndOf(empty.Item2) - empty.Item1.StartOf(empty.Item2), 1, "only its argument is dropped");

        var countdown = BuildOf(Find("Countdown"));
        var tail = countdown.Item(5);
        Require(!countdown.Layout.TryGetReturn(tail, out word), "a self tail call is a jump");
        Equal(countdown.Layout.EndOf(tail) - countdown.Layout.StartOf(tail), 4, "it stores the argument and branches");
    }

    private static void CheckPeepholes()
    {
        var full = At("StoreLoadInt", 2);
        Equal(full.Item1.EndOf(full.Item2), full.Item1.StartOf(full.Item2), "a 32-bit reload after its store is dropped");
        var narrow = At("StoreLoadBool", 2);
        Require(narrow.Item1.EndOf(narrow.Item2) > narrow.Item1.StartOf(narrow.Item2), "a bool reload is kept");
        Equal(Span("CompareZero", 1, 2), 1, "zero and ceq fuse into one operation");
        Equal(Span("AddOne", 1, 2), 1, "one and add fuse into one operation");
        Require(Span("AddTwo", 1, 2) > 1, "other constants do not fuse");
    }

    private static void CheckBranches()
    {
        Equal(Span("ShortBranch", 0, 0), 2, "a forward branch in a small body is short");
        Equal(Span("LongBranch", 0, 0), 3, "a forward branch in a body over 25000 bytes is long");
        var tail = MintLayout.Build(Find("UnreachableTail"));
        Equal(tail.Length, 3, "code after an unconditional branch is not translated");
    }

    private static void CheckConstrainedCalls()
    {
        var direct = At("ConstrainedValue", 2);
        Equal(ReturnOf(direct.Item1, direct.Item2) - direct.Item1.OperationOf(direct.Item2), 3,
            "a value type that implements the method is called directly");
        var boxed = At("ConstrainedClass", 2);
        Equal(ReturnOf(boxed.Item1, boxed.Item2) - boxed.Item1.OperationOf(boxed.Item2), 5,
            "otherwise the constrained call is dispatched");
    }

    private static void CheckGenericBinding()
    {
        var bound = At("GenericValueResult", 1);
        Equal(bound.Item1.EndOf(bound.Item2) - ReturnOf(bound.Item1, bound.Item2), 4,
            "a type argument that is a value type makes the result a value");
        var reference = At("GenericReferenceResult", 1);
        Equal(reference.Item1.EndOf(reference.Item2), ReturnOf(reference.Item1, reference.Item2),
            "a reference type argument does not");
        Equal(Span("BoxReference", 1, 1), 0, "boxing a reference type emits nothing");
        Equal(Span("BoxValue", 1, 1), 2, "boxing a value emits the box operation");
    }

    private static void CheckForeignBox(ModuleDefinition reloaded)
    {
        var first = At("BoxForeignEnum", 4);
        int word = ReturnOf(first.Item1, first.Item2);
        Equal(Span("BoxForeignEnum", 1, 1), 2, "boxing an enum of another assembly emits the box operation");
        var named = reloaded.GetType("Fixture.Calendar").Methods.Single(method => method.Name == "Name");
        Require(named.Parameters[0].ParameterType.IsValueType, "the signature names a value type");
        var second = At("BoxForeignEnum", 4);
        Equal(ReturnOf(second.Item1, second.Item2), word, "the word does not depend on what was read before");
        Require(second.Item1.WasReturn(second.Item2, word - 2), "the word of an earlier save is known");
        Require(!second.Item1.WasReturn(second.Item2, word - 1) && !second.Item1.WasReturn(second.Item2, word - 4),
            "other words are not");
    }

    private static void CheckKept(byte[] image)
    {
        foreach (var method in host.Methods.Where(method => method.HasBody))
        {
            var kept = MintLayout.Of(method);
            Require(ReferenceEquals(MintLayout.Of(method), kept), "the layout of " + method.Name + " is built once");
            var fresh = MintLayout.Build(method);
            Equal(kept.Length, fresh.Length, "the kept length of " + method.Name);
            foreach (var instruction in method.Body.Instructions)
            {
                int word, expected;
                bool returns = fresh.TryGetReturn(instruction, out expected);
                Require(kept.TryGetReturn(instruction, out word) == returns && word == expected,
                    "the kept return word in " + method.Name);
                bool reached = fresh.TryGetDepth(instruction, out expected);
                Require(kept.TryGetDepth(instruction, out word) == reached && word == expected,
                    "the kept depth in " + method.Name);
            }
        }
        // A new image can resolve a method that an earlier layout had to guess.
        var first = MintLayout.Of(Find("AddTwo"));
        typeof(MintLayout).Assembly.GetType("OpenHood.Compat.SavedTaskLayout", true)
            .GetMethod("Register", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic)
            .Invoke(null, new object[] { image });
        Require(!ReferenceEquals(MintLayout.Of(Find("AddTwo")), first), "a registered image drops the kept layouts");
    }

    private struct Built
    {
        internal MintLayout Layout;
        internal MethodDefinition Method;
        internal Instruction Item(int index) { return Method.Body.Instructions[index]; }
    }

    private static Built BuildOf(MethodDefinition method)
    {
        return new Built { Layout = MintLayout.Build(method), Method = method };
    }

    private static Tuple<MintLayout, Instruction> At(string name, int index)
    {
        var method = Find(name);
        return Tuple.Create(MintLayout.Build(method), method.Body.Instructions[index]);
    }

    private static int Span(string name, int first, int last)
    {
        var method = Find(name);
        var layout = MintLayout.Build(method);
        return layout.EndOf(method.Body.Instructions[last]) - layout.StartOf(method.Body.Instructions[first]);
    }

    private static int ReturnOf(MintLayout layout, Instruction call)
    {
        int word;
        Require(layout.TryGetReturn(call, out word), "the call at IL_" + call.Offset.ToString("x4") + " " + call + " returns");
        return word;
    }

    private static MethodDefinition Find(string name)
    {
        foreach (var method in host.Methods)
            if (method.Name == name)
                return method;
        throw new InvalidOperationException("missing fixture method " + name);
    }

    private static GenericInstanceType Instance(TypeReference type, TypeReference argument)
    {
        var instance = new GenericInstanceType(type);
        instance.GenericArguments.Add(argument);
        return instance;
    }

    private static MethodReference Instantiated(MethodDefinition method, GenericInstanceType owner)
    {
        var reference = new MethodReference(method.Name, method.ReturnType, owner) { HasThis = method.HasThis };
        foreach (var parameter in method.Parameters)
            reference.Parameters.Add(new ParameterDefinition(parameter.ParameterType));
        return reference;
    }

    private static MethodDefinition Dispose(TypeDefinition type, MethodReference contract)
    {
        var method = new MethodDefinition("Dispose", MethodAttributes.Public | MethodAttributes.Virtual
            | MethodAttributes.Final | MethodAttributes.HideBySig | MethodAttributes.NewSlot, module.TypeSystem.Void);
        method.Overrides.Add(contract);
        type.Methods.Add(method);
        return method;
    }

    private static MethodDefinition Static(TypeDefinition type, string name, TypeReference result,
        params TypeReference[] parameters)
    {
        var method = new MethodDefinition(name, MethodAttributes.Public | MethodAttributes.Static
            | MethodAttributes.HideBySig, result);
        foreach (var parameter in parameters)
            method.Parameters.Add(new ParameterDefinition(parameter));
        type.Methods.Add(method);
        return method;
    }

    private static void Case(string name, TypeReference result, Action<ILProcessor> emit, bool isStatic = true,
        params TypeReference[] locals)
    {
        var attributes = MethodAttributes.Public | MethodAttributes.HideBySig;
        if (isStatic)
            attributes |= MethodAttributes.Static;
        var method = new MethodDefinition(name, attributes, result);
        host.Methods.Add(method);
        Body(method, locals.Length != 0, emit, locals);
    }

    private static void Body(MethodDefinition method, bool keepLocals, Action<ILProcessor> emit,
        params TypeReference[] locals)
    {
        foreach (var local in locals)
            method.Body.Variables.Add(new VariableDefinition(local));
        method.Body.InitLocals = keepLocals;
        emit(method.Body.GetILProcessor());
    }

    private static void Skip(ILProcessor il, int filler)
    {
        var end = il.Create(OpCodes.Ret);
        il.Emit(OpCodes.Br, end);
        for (int index = 0; index < filler; ++index)
            il.Emit(OpCodes.Nop);
        il.Append(end);
    }

    private static void Equal(int actual, int expected, string rule)
    {
        Require(actual == expected, rule + " (expected " + expected + ", got " + actual + ")");
    }

    private static void Require(bool condition, string rule)
    {
        if (!condition)
            throw new InvalidOperationException(rule);
    }
}
