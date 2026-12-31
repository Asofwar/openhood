using System;
using System.Reflection;
using System.Runtime.InteropServices;
using OpenHood.Compat;

public static class WorldEventBridgeTests
{
    private static readonly Type Bridge = typeof(BootTrace).Assembly.GetType("OpenHood.Compat.WorldEventBridge", true);
    private static int calls;
    private static ulong last;

    private static void OnEffectFinished(ulong effect)
    {
        ++calls;
        last = effect;
        if (effect == 7) throw new InvalidOperationException("A handler that fails.");
    }

    private static bool ShouldDoorBeVisible(ulong door)
    {
        return door == 8;
    }

    private static bool FailingQuestion(ulong door)
    {
        throw new InvalidOperationException("A question that fails.");
    }

    private static int DepreciatedValue(ulong guid)
    {
        return (int)guid + 1;
    }

    private static void Register(uint id, string method)
    {
        IntPtr type = Marshal.StringToHGlobalUni("WorldEventBridgeTests, oh-compat-tests");
        IntPtr name = Marshal.StringToHGlobalUni(method);
        try
        {
            Invoke("Register", 0u, id, type, name);
        }
        finally
        {
            Marshal.FreeHGlobal(type);
            Marshal.FreeHGlobal(name);
        }
    }

    private static void ExpectAnswer(uint id, ulong guid, int status, int result)
    {
        var args = new object[] { id, guid, 5 };
        object got = Bridge.GetMethod("Query", BindingFlags.NonPublic | BindingFlags.Static).Invoke(null, args);
        if ((int)got != status || (int)args[2] != result)
            throw new InvalidOperationException("Event " + id + " answered " + got + " with " + args[2] + ".");
    }

    private static void Invoke(string name, params object[] args)
    {
        var method = Bridge.GetMethod(name, BindingFlags.NonPublic | BindingFlags.Static);
        if (method == null) throw new MissingMethodException(Bridge.FullName, name);
        method.Invoke(null, args);
    }

    private static void Expect(int count, ulong effect)
    {
        if (calls != count || last != effect)
            throw new InvalidOperationException("Got " + calls + " ends, the last of " + last + ".");
    }

    private static int funds;
    private static object[] balloon;

    private static int FamilyFundsQueryAvailable() { return funds; }
    private static bool FamilyFundsCanBeCharged() { return true; }
    private static bool FamilyFundsMakeChange(int amount)
    {
        if (amount < -funds) return false;
        funds += amount;
        return true;
    }
    private static void OnBuildBuyFeedback(uint code, uint group, uint type, string text,
        float x, float y, float z, ulong blocking)
    {
        balloon = new object[] { code, group, type, text, x, y, z, blocking };
    }

    // The handlers that the scripts put behind the same events.
    private static int QueryFunds(object sender, EventArgs args) { return funds; }
    private static bool CanCharge(object sender, EventArgs args) { return true; }
    private static bool ChangeFunds(object sender, EventArgs args)
    {
        return FamilyFundsMakeChange((int)args.GetType().GetProperty("Amount").GetValue(args, null));
    }
    private static void ShowBalloon(object sender, EventArgs args)
    {
        Type type = args.GetType();
        balloon = new object[] { type.GetProperty("FeedbackCode").GetValue(args, null),
            type.GetProperty("FeedbackString").GetValue(args, null) };
    }

    private static void Bind(uint id, string type, string method)
    {
        IntPtr a = Marshal.StringToHGlobalUni(type), b = Marshal.StringToHGlobalUni(method);
        try { Invoke("Register", 0u, id, a, b); }
        finally { Marshal.FreeHGlobal(a); Marshal.FreeHGlobal(b); }
    }

    private static int Tool(uint id, ulong target, ulong argument, IntPtr data)
    {
        return (int)Bridge.GetMethod("DispatchTool", BindingFlags.NonPublic | BindingFlags.Static)
            .Invoke(null, new object[] { id, target, argument, data });
    }

    private static void Require(bool condition, string what)
    {
        if (!condition) throw new InvalidOperationException(what);
    }

    private static void CheckFunds(string world)
    {
        Bind(49, world, "FamilyFundsQueryAvailable");
        Bind(50, world, "FamilyFundsMakeChange");
        Bind(51, world, "FamilyFundsCanBeCharged");
        Bind(63, world, "OnBuildBuyFeedback");
        funds = 100;
        balloon = null;
        Require(Tool(51, 0, 0, IntPtr.Zero) == 1, "a family can be charged");
        Require(Tool(49, 0, 0, IntPtr.Zero) == 100, "the scripts tell the funds");
        Require(Tool(50, 0, unchecked((ulong)-75L), IntPtr.Zero) == 1 && funds == 25, "a purchase");
        Require(Tool(50, 0, 40, IntPtr.Zero) == 1 && funds == 65, "a sale");
        Require(Tool(49, 0, 0, IntPtr.Zero) == 65, "the funds after both");
        const string text = "CantAfford";
        IntPtr data = Marshal.AllocHGlobal(16 + text.Length * 2);
        try
        {
            Marshal.Copy(new float[] { 1.5f, -2, 3 }, 0, data, 3);
            Marshal.WriteInt32(data, 12, text.Length);
            Marshal.Copy(text.ToCharArray(), 0, IntPtr.Add(data, 16), text.Length);
            Require(Tool(63, 0, 24, data) == 1, "the refusal is shown");
        }
        finally { Marshal.FreeHGlobal(data); }
    }

    private static void CheckInstalledFunds(string folder)
    {
        Assembly scripts = Assembly.LoadFrom(System.IO.Path.Combine(folder, "SimIFace.dll"));
        Type world = scripts.GetType("Sims3.SimIFace.World", true);
        var pairs = new[] { "FamilyFundsQueryAvailableCallback", "QueryFunds",
            "FamilyFundsMakeChangeCallback", "ChangeFunds", "FamilyFundsCanBeChargedCallback", "CanCharge",
            "OnBuildBuyFeedbackCallback", "ShowBalloon" };
        for (int i = 0; i < pairs.Length; i += 2)
        {
            FieldInfo field = world.GetField(pairs[i], BindingFlags.Public | BindingFlags.Static);
            MethodInfo handler = typeof(WorldEventBridgeTests).GetMethod(pairs[i + 1],
                BindingFlags.NonPublic | BindingFlags.Static);
            field.SetValue(null, Delegate.CreateDelegate(field.FieldType, handler));
        }
        CheckFunds("Sims3.SimIFace.World, SimIFace");
        Require((uint)balloon[0] == 24 && (string)balloon[1] == "CantAfford", "the scripts show the refusal");
        Console.WriteLine("Family funds pass through the installed scripts.");
    }

    // A search for the handler lists every loaded assembly, which fills the
    // nursery many times over; a kept handler allocates nothing.
    private static void CheckKeptHandler()
    {
        Type binding = Bridge.GetNestedType("Binding", BindingFlags.NonPublic);
        object slot = Activator.CreateInstance(binding, true);
        FieldInfo type = binding.GetField("TypeName", BindingFlags.NonPublic | BindingFlags.Instance);
        type.SetValue(slot, "WorldEventBridgeTests, oh-compat-tests");
        FieldInfo name = binding.GetField("MethodName", BindingFlags.NonPublic | BindingFlags.Instance);
        name.SetValue(slot, "NotYetThere");
        var resolve = (Func<MethodInfo>)Delegate.CreateDelegate(typeof(Func<MethodInfo>), slot,
            binding.GetMethod("Resolve", BindingFlags.NonPublic | BindingFlags.Instance));
        Require(resolve() == null, "a missing handler");
        name.SetValue(slot, "ShouldDoorBeVisible");
        Require(resolve() != null, "a missing handler is looked for again");
        int before = GC.CollectionCount(0);
        for (int i = 0; i < 20000; ++i) resolve();
        int collections = GC.CollectionCount(0) - before;
        Require(collections <= 1, "a found handler is kept, not looked for: " + collections + " collections");
    }

    public static int Main(string[] arguments)
    {
        if (arguments.Length == 1)
        {
            CheckInstalledFunds(arguments[0]);
            return 0;
        }
        CheckKeptHandler();
        CheckFunds("WorldEventBridgeTests, oh-compat-tests");
        var shown = new object[] { 24u, 1u, 0u, "CantAfford", 1.5f, -2f, 3f, 0ul };
        for (int i = 0; i < shown.Length; ++i) Require(shown[i].Equals(balloon[i]), "balloon argument " + i);

        const ulong effect = 0xFEDCBA9876543210;
        Invoke("DeliverEffectFinished", effect);
        Expect(0, 0);
        IntPtr type = Marshal.StringToHGlobalUni("WorldEventBridgeTests, oh-compat-tests");
        IntPtr method = Marshal.StringToHGlobalUni("OnEffectFinished");
        try
        {
            Invoke("Register", 3u, 0u, type, method);
        }
        finally
        {
            // The bridge keeps names, never the caller's pointers.
            Marshal.FreeHGlobal(type);
            Marshal.FreeHGlobal(method);
        }
        Invoke("DeliverEffectFinished", effect);
        Expect(1, effect);
        // A failing handler must not unwind into the native caller.
        Invoke("DeliverEffectFinished", 7ul);
        Expect(2, 7);
        // A question without a handler has no answer; numbers and flags both reach the core.
        ExpectAnswer(69, 8, 0, 0);
        Register(69, "ShouldDoorBeVisible");
        Register(48, "DepreciatedValue");
        ExpectAnswer(69, 8, 1, 1);
        ExpectAnswer(69, 9, 1, 0);
        ExpectAnswer(48, 9, 1, 10);
        // A question that fails has no answer and does not unwind into the native caller.
        Register(69, "FailingQuestion");
        ExpectAnswer(69, 8, -2, 0);
        Console.WriteLine("World event bridge tests passed.");
        return 0;
    }
}
