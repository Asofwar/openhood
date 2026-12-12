using System;
using System.Diagnostics;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Threading;
using OpenHood.Compat;

public static class FrameCallbackProbe
{
    public static int Main(string[] args)
    {
        var images = new Dictionary<string, byte[]>();
        foreach (string file in Directory.GetFiles(args[0], "*.dll"))
        {
            var bytes = File.ReadAllBytes(file);
            images.Add(AssemblyName.GetAssemblyName(file).Name, bytes);
            AssemblyRewriter.RegisterDependency(bytes);
        }
        AppDomain.CurrentDomain.AssemblyResolve += (sender, request) =>
        {
            byte[] image;
            return images.TryGetValue(new AssemblyName(request.Name).Name, out image)
                ? Assembly.Load(AssemblyRewriter.Rewrite(image)) : null;
        };
        return Run(unchecked((long)ulong.Parse(args[1], CultureInfo.InvariantCulture))) ? 0 : 1;
    }

    public static bool Run(long signedLot)
    {
        const BindingFlags instance = BindingFlags.NonPublic | BindingFlags.Public | BindingFlags.Instance;
        var type = Assembly.Load("ScriptCore").GetType("ScriptCore.GameUtils", true);
        var owner = Activator.CreateInstance(type, true);
        var callbackOwner = type.BaseType;
        var callback = (Delegate)callbackOwner.GetProperty("CallbackDelegate", instance).GetValue(owner, null);
        var result = callbackOwner.GetMethod("GetCallbackResult", instance, null, new[] { typeof(object) }, null);
        var method = typeof(ManagedTaskBridge).GetMethod("WaitForSelectedFrame",
            BindingFlags.NonPublic | BindingFlags.Static);
        var wait = (Action<Delegate, ulong>)Delegate.CreateDelegate(typeof(Action<Delegate, ulong>), method);
        const ulong task = 719;
        using (var finished = new ManualResetEvent(false))
        {
            bool accepted = false;
            ManagedTaskBridge.Start(task, delegate
            {
                try
                {
                    wait(callback, unchecked((ulong)signedLot));
                    accepted = Equals(result.Invoke(owner, new object[] { task }), true);
                }
                finally { finished.Set(); }
            });
            var timeout = Stopwatch.StartNew();
            while (!finished.WaitOne(0) && timeout.Elapsed < TimeSpan.FromMinutes(5))
            {
                ManagedTaskBridge.AdvanceTo(0);
                finished.WaitOne(20);
            }
            return accepted && finished.WaitOne(0);
        }
    }
}
