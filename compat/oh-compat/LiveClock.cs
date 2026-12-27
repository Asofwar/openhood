using System;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    // Runs the scheduler up to the live clock, once for each frame of a window.
    internal sealed class LiveClock : IDisposable
    {
        private bool running;

        // Returns the managed dispatches of the frame.
        internal int Dispatch()
        {
            if (!running)
            {
                if (StartClock(checked((ulong)ManagedTaskBridge.Now())) != 1)
                    throw new InvalidOperationException("Unable to start the live game clock.");
                running = true;
            }

            ulong horizon = NextFrame();
            if (horizon > long.MaxValue)
                throw new InvalidOperationException("Unable to advance the live game clock.");
            return ManagedTaskBridge.AdvanceTo((long)horizon);
        }

        public void Dispose()
        {
            if (running)
            {
                StopClock();
                running = false;
            }
        }

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_saved_clock_start", ExactSpelling = true)]
        private static extern int StartClock(ulong horizon);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_saved_clock_next_frame", ExactSpelling = true)]
        private static extern ulong NextFrame();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_saved_clock_stop", ExactSpelling = true)]
        private static extern void StopClock();
    }
}
