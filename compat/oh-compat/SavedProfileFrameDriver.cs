using System;
using System.Reflection;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    // Live frame production uses the saved renderer and the same scheduler that
    // runs startup and world tasks. Profiling observes the resulting game ticks.
    internal sealed class SavedProfileFrameDriver : IDisposable
    {
        private readonly ulong lotId;
        private readonly Func<bool> sceneReady;
        private bool clockRunning;
        // One native scheduler step, which returns its dispatches. A fixture replaces it.
        private Func<int> schedule;
        internal long Frames { get; private set; }
        internal long Dispatches { get; private set; }
        // Set for an interactive session: the game may leave for a state it cannot follow.
        internal Func<bool> HasLeft { private get; set; }
        internal Func<string> Describe { private get; set; }

        internal SavedProfileFrameDriver(ulong lotId, Func<bool> sceneReady)
        {
            if (lotId == 0)
                throw new ArgumentOutOfRangeException("lotId");
            this.lotId = lotId;
            this.sceneReady = sceneReady;
            schedule = Schedule;
        }

        internal static Func<bool> BindLiveState(Assembly gameplay)
        {
            var gameStates = gameplay.GetType("Sims3.Gameplay.GameStates", true);
            var state = gameStates.GetProperty("IsLiveState", BindingFlags.Public | BindingFlags.Static);
            if (state == null || state.PropertyType != typeof(bool) || state.GetGetMethod() == null)
                throw new MissingMemberException(gameStates.FullName, "IsLiveState");
            return (Func<bool>)Delegate.CreateDelegate(typeof(Func<bool>), state.GetGetMethod());
        }

        internal void AdvanceFrame()
        {
            if (HasLeft != null && HasLeft())
                return;
            RequireScene();
            int dispatched = schedule();
            // The next game state may already have reset the managed clock.
            if (HasLeft != null && HasLeft())
                return;
            ManagedTaskBridge.VerifySimClock();
            RequireScene();
            if (Render(lotId, ManagedTaskBridge.WorldSecondsOfDay()) == 0)
                throw new InvalidOperationException("No completed rendered frame for the active saved lot.");
            Frames = checked(Frames + 1);
            Dispatches = checked(Dispatches + dispatched);
        }

        private int Schedule()
        {
            if (!clockRunning)
            {
                if (StartClock(checked((ulong)ManagedTaskBridge.Now())) != 1)
                    throw new InvalidOperationException("Unable to start the saved-world game clock.");
                clockRunning = true;
            }

            ulong horizon = NextFrame();
            if (horizon > long.MaxValue)
                throw new InvalidOperationException("Unable to advance the saved-world game clock.");
            return ManagedTaskBridge.AdvanceTo((long)horizon);
        }

        private void RequireScene()
        {
            if (!sceneReady())
                throw new InvalidOperationException("The saved scene is not ready or left the original live state"
                    + (Describe == null ? "." : "; " + Describe()));
        }

        public void Dispose()
        {
            if (clockRunning)
            {
                StopClock();
                clockRunning = false;
            }
        }

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_saved_clock_start", ExactSpelling = true)]
        private static extern int StartClock(ulong horizon);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_saved_clock_next_frame", ExactSpelling = true)]
        private static extern ulong NextFrame();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_saved_clock_stop", ExactSpelling = true)]
        private static extern void StopClock();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_saved_produce_timed_frame", ExactSpelling = true)]
        private static extern ulong Render(ulong lot, float worldSeconds);
    }
}
