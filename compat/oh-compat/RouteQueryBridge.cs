using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Passes the end of a route to the handlers of world event 58.</summary>
    internal static class RouteQueryBridge
    {
        private const uint obstaclesEncountered = 58;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void OffPath(ulong router);
        private static readonly OffPath offPath = ReportOffPath;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_route_off_path", ExactSpelling = true)]
        private static extern int EnableOffPath(IntPtr callback);

        internal static void Enable()
        {
            if (EnableOffPath(Marshal.GetFunctionPointerForDelegate(offPath)) != 1)
                throw new InvalidOperationException("Unable to initialize the off-path callback.");
        }

        // The handler takes one array: the router, the forced replan and then
        // the obstacles. A Sim away from its goal has no obstacle to name.
        private static void ReportOffPath(ulong router)
        {
            try
            {
                object result;
                WorldEventBridge.World(obstaclesEncountered, out result, (object)new object[] { router, true });
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Off-path event failed for " + router + ": " + error);
            }
        }
    }
}
