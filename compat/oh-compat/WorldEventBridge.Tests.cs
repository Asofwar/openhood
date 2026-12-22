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

    public static int Main(string[] arguments)
    {
        if (arguments.Length == 1)
        {
            CheckInstalledFunds(arguments[0]);
            return 0;
        }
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
        Console.WriteLine("World event bridge tests passed.");
        return 0;
    }
}
