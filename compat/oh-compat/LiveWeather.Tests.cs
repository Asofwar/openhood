using System;
using System.Collections.Generic;
using System.Reflection;
using OpenHood.Compat;
using Sims3.Gameplay.Seasons;
using Sims3.SimIFace.Enums;

public static class LiveWeatherTests
{
    private const BindingFlags Hidden = BindingFlags.Instance | BindingFlags.NonPublic;
    private const long Hour = 100;
    private static readonly List<string> Log = new List<string>();

    public static int Main()
    {
        VerifyStorm();
        VerifyOtherCalls();
        VerifySilentWorlds();
        Console.WriteLine("Live weather check passed.");
        return 0;
    }

    private static void VerifyStorm()
    {
        var seasons = SeasonsManager.Reset();
        object storm = Request(0, 3);
        Require(Log.Count == 1 && Sims3.SimIFace.Simulator.Tasks.Count == 0, "nothing happens before a frame");
        Observe(storm, 0);
        Observe(storm, 1);
        Require(Sims3.SimIFace.Simulator.Tasks.Count == 1 && SeasonsManager.Calls.Count == 0,
            "one call, from a script task of the game");
        Sims3.SimIFace.Simulator.RunTasks();
        Require(SeasonsManager.Calls.Count == 1 && SeasonsManager.Calls[0] == "Rain Heavy 3 70",
            "a storm is the Weather Machine's rain");
        Require(Logged("ForceRequestWeatherWithIntensityAndTemperature(Rain, Heavy, 3, 70) returned"),
            "the log names the call");

        // Only changes are logged.
        Log.Clear();
        var rain = seasons.Rain(PrecipitationIntensity.Light);
        seasons.Update(2);
        Observe(storm, 2);
        Require(Log.Count == 2 && Logged("SeasonsManager.Simulate updates the weather")
            && Logged("season Summer, weather Rain Light"), "report the running task and the rain");
        seasons.Update(3);
        Observe(storm, 3);
        Require(Log.Count == 2, "an unchanged weather is not logged again");
        rain.Strike(30);
        Observe(storm, 3);
        Require(Log.Count == 2, "a light rain skips its lightning");
        rain.Intensity = PrecipitationIntensity.Heavy;
        Observe(storm, 4);
        Require(Log.Count == 3 && Logged("weather Rain Heavy"), "report the intensity");
        rain.Strike(40);
        Observe(storm, 5);
        Observe(storm, 6);
        Require(Log.Count == 4 && Logged("lightning"), "one line for one lightning");
        Observe(storm, 3 + Hour);
        Observe(storm, 4 + Hour);
        Require(Log.Count == 5 && Logged("has not updated the weather for a game hour"), "report a dead task once");
    }

    private static void VerifyOtherCalls()
    {
        foreach (var expected in new[]
        {
            new { Season = 0, Weather = 4, Call = "Snow Heavy 3 15" },
            new { Season = 0, Weather = 5, Call = "Hail 3" },
            new { Season = 0, Weather = 2, Call = "Fog 3" },
            new { Season = 4, Weather = 0, Call = "Winter" }
        })
        {
            SeasonsManager.Reset();
            object request = Request(expected.Season, expected.Weather);
            Observe(request, 0);
            Sims3.SimIFace.Simulator.RunTasks();
            Require(SeasonsManager.Calls.Count == 1 && SeasonsManager.Calls[0] == expected.Call, expected.Call);
        }
        foreach (var wrong in new[] { new[] { 0, 0 }, new[] { 1, 3 }, new[] { 3, 0 } })
        {
            bool rejected = false;
            try { Request(wrong[0], wrong[1]); }
            catch (TargetInvocationException) { rejected = true; }
            Require(rejected, "a request is one known season or weather");
        }
    }

    private static void VerifySilentWorlds()
    {
        SeasonsManager.Reset();
        SeasonsManager.Enabled = false;
        object request = Request(0, 3);
        Observe(request, 0);
        Observe(request, 1);
        Require(Sims3.SimIFace.Simulator.Tasks.Count == 0 && Log.Count == 2 && Logged("no seasons in this world"),
            "a world without seasons gets no call");

        // The game drops exceptions of a task, the log keeps them.
        SeasonsManager.Reset();
        SeasonsManager.Refuse = true;
        request = Request(0, 5);
        Observe(request, 0);
        bool thrown = false;
        try { Sims3.SimIFace.Simulator.RunTasks(); }
        catch (TargetInvocationException) { thrown = true; }
        Require(thrown && Logged("the call failed: System.InvalidOperationException: no | weather"), "one line for one error");
    }

    private static object Request(int season, int weather)
    {
        Log.Clear();
        Sims3.SimIFace.Simulator.Tasks.Clear();
        var fixture = typeof(LiveWeatherTests).Assembly;
        return Activator.CreateInstance(typeof(BootTrace).Assembly.GetType("OpenHood.Compat.LiveWeather", true),
            Hidden, null, new object[] { fixture, fixture, season, weather, Hour, new Action<string>(Log.Add) }, null);
    }

    private static void Observe(object request, long elapsed)
    {
        request.GetType().GetMethod("Observe", Hidden).Invoke(request, new object[] { elapsed });
    }

    private static bool Logged(string text)
    {
        return Log.Exists(line => line.StartsWith("OPENHOOD_LIVE_WEATHER: ") && line.Contains(text));
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
            throw new InvalidOperationException("Live weather check failed: " + message + "\n" + string.Join("\n", Log));
    }
}

namespace Sims3.SimIFace
{
    public static class Simulator
    {
        public static readonly List<object> Tasks = new List<object>();
        public static ulong AddObject(object task)
        {
            Tasks.Add(task);
            return 1;
        }

        public static void RunTasks()
        {
            foreach (Sims3.Gameplay.OneShotFunctionTask task in Tasks)
                task.Function();
            Tasks.Clear();
        }
    }
}

namespace Sims3.SimIFace.Enums
{
    public enum Season : byte { Summer = 1, Fall = 2, Winter = 4, Spring = 8 }
    public enum Weather : short { None, Sunny, Fog, Rain, Snow, Hail }
    public enum PrecipitationIntensity : short { None = -1, Light, Moderate, Heavy }
}

namespace Sims3.Gameplay
{
    public delegate void Function();

    public sealed class OneShotFunctionTask
    {
        public OneShotFunctionTask(Function function) { Function = function; }
        public Function Function { get; private set; }
    }
}

namespace Sims3.Gameplay.Objects.Rewards
{
    public class WeatherMachine
    {
        private static float kWeatherLength = 3f;
        private static int[] kCreateStormMinMaxRainTemp = { 60, 80 };
        private static int[] kCreateStormMinMaxSnowTemp = { 0, 30 };

        public static object[] Tuned()
        {
            return new object[] { kWeatherLength, kCreateStormMinMaxRainTemp, kCreateStormMinMaxSnowTemp };
        }
    }
}

namespace Sims3.Gameplay.Seasons
{
    public struct DateAndTime
    {
        public long Ticks;
    }

    public sealed class SeasonsManager
    {
        public sealed class RainEvent
        {
            private static PrecipitationIntensity kMinimumPrecipitationIntensityForLightning =
                PrecipitationIntensity.Moderate;
            private DateAndTime mNextLightningTime = new DateAndTime { Ticks = 20 };
            public PrecipitationIntensity Intensity;
            public void Strike(long next) { mNextLightningTime = new DateAndTime { Ticks = next }; }
            public bool Strikes(long now)
            {
                return now >= mNextLightningTime.Ticks && Intensity >= kMinimumPrecipitationIntensityForLightning;
            }
        }

        private sealed class WeatherManager
        {
            private RainEvent mCurrentEvent;
            public RainEvent Event
            {
                get { return mCurrentEvent; }
                set { mCurrentEvent = value; }
            }
        }

        public static readonly List<string> Calls = new List<string>();
        private static SeasonsManager sInstance;
        private WeatherManager mWeatherManager = new WeatherManager();
        private DateAndTime mLastUpdateTime;

        public static bool Enabled { get; set; }
        public static bool Refuse { get; set; }
        public static Season CurrentSeason { get { return Season.Summer; } }
        public static Weather CurrentWeather
        {
            get { return sInstance.mWeatherManager.Event == null ? Weather.Sunny : Weather.Rain; }
        }

        public static float PrecipitationIntensityValue
        {
            get { return sInstance.mWeatherManager.Event == null ? -1f : (float)sInstance.mWeatherManager.Event.Intensity; }
        }

        public static SeasonsManager Reset()
        {
            Calls.Clear();
            Refuse = false;
            Enabled = true;
            return sInstance = new SeasonsManager();
        }

        public RainEvent Rain(PrecipitationIntensity intensity)
        {
            return mWeatherManager.Event = new RainEvent { Intensity = intensity };
        }

        public void Update(long ticks) { mLastUpdateTime = new DateAndTime { Ticks = ticks }; }
        public long Updated { get { return mLastUpdateTime.Ticks; } }

        public static bool IsRaining(out PrecipitationIntensity intensity)
        {
            var rain = sInstance.mWeatherManager.Event;
            intensity = rain == null ? PrecipitationIntensity.None : rain.Intensity;
            return rain != null;
        }

        public static bool IsSnowing(out PrecipitationIntensity intensity)
        {
            intensity = PrecipitationIntensity.None;
            return false;
        }

        public static void ForceRequestSeason(Season season) { Calls.Add(season.ToString()); }
        public static void ForceRequestWeather(Weather weather) { throw new InvalidOperationException("Expected a duration."); }
        public static void ForceRequestWeather(Weather weather, float hours)
        {
            if (Refuse)
                throw new InvalidOperationException("no\r\nweather");
            Calls.Add(weather + " " + hours);
        }

        public static void ForceRequestWeatherWithIntensityAndTemperature(Weather weather,
            PrecipitationIntensity intensity, float hours, float temperature)
        {
            Calls.Add(weather + " " + intensity + " " + hours + " " + temperature);
        }
    }
}
