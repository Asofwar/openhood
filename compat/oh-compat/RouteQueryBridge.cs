using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>Asks the handlers of world events 58 and 60 how a route ends.</summary>
    internal static class RouteQueryBridge
    {
        private const uint obstaclesEncountered = 58;
        private const uint isOkToTurn = 60;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void OffPath(ulong router);
        private static readonly OffPath offPath = ReportOffPath;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int Turn(ulong router, ulong target, IntPtr pose, IntPtr ignored, uint ignoredCount,
            IntPtr turnIgnored, uint turnIgnoredCount, uint whole);
        private static readonly Turn turn = AllowTurn;

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_route_off_path", ExactSpelling = true)]
        private static extern int EnableOffPath(IntPtr callback);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_save_enable_route_turn", ExactSpelling = true)]
        private static extern int EnableTurn(IntPtr callback);

        internal static void Enable()
        {
            if (EnableTurn(Marshal.GetFunctionPointerForDelegate(turn)) != 1)
                throw new InvalidOperationException("Unable to initialize the final turn callback.");
            if (EnableOffPath(Marshal.GetFunctionPointerForDelegate(offPath)) != 1)
                throw new InvalidOperationException("Unable to initialize the off-path callback.");
        }

        private static ulong[] Copy(IntPtr items, uint count)
        {
            var bits = new long[count];
            if (count > 0) Marshal.Copy(items, bits, 0, bits.Length);
            return Array.ConvertAll(bits, item => unchecked((ulong)item));
        }

        // Only a handler's own refusal stops the Sim. A missing or broken
        // handler must not fail a route that works.
        private static int AllowTurn(ulong router, ulong target, IntPtr pose, IntPtr ignored, uint ignoredCount,
            IntPtr turnIgnored, uint turnIgnoredCount, uint whole)
        {
            try
            {
                var p = new float[7];
                Marshal.Copy(pose, p, 0, p.Length);
                object result;
                WorldEventBridge.World(isOkToTurn, out result, router, target, p[0], p[1], p[2], p[3], p[4], p[5], p[6],
                    Copy(ignored, ignoredCount), Copy(turnIgnored, turnIgnoredCount), whole != 0);
                return result is bool && !(bool)result ? 0 : 1;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Final turn query failed for " + router + ": " + error);
                return 1;
            }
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
