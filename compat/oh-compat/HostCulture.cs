using System.Globalization;
using System.Threading;

namespace OpenHood.Compat
{
    /// <summary>Gives managed game code the culture of the original runtime.</summary>
    /// <remarks>
    /// The game's embedded runtime formats and parses numbers with the
    /// invariant culture. A modern Mono takes the user's culture, where
    /// <c>float.TryParse("0.5")</c> fails on a decimal comma locale and the
    /// tuning parsers fall back to their failure values.
    /// </remarks>
    public static class HostCulture
    {
        /// <summary>Uses the invariant culture on this thread and every thread created later.</summary>
        public static bool Apply()
        {
            CultureInfo invariant = CultureInfo.InvariantCulture;
            CultureInfo.DefaultThreadCurrentCulture = invariant;
            CultureInfo.DefaultThreadCurrentUICulture = invariant;
            Thread.CurrentThread.CurrentCulture = invariant;
            Thread.CurrentThread.CurrentUICulture = invariant;
            return true;
        }
    }
}
