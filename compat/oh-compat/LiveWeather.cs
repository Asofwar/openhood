using System;
using System.Reflection;

namespace OpenHood.Compat
{
    // A developer request for weather or a season in a live session. It makes
    // one call of the game's own season scripts and then reports how the
    // weather goes on. Weather comes as from the game's Weather Machine, with
    // its duration and temperatures.
    internal sealed class LiveWeather
    {
        private const string Prefix = "OPENHOOD_LIVE_WEATHER: ";
        private const string Enums = "Sims3.SimIFace.Enums.";
        private const int Rain = 3;
        private const int Snow = 4;
        private const BindingFlags Instance =
            BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
        private const BindingFlags Static =
            BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

        private static LiveWeather current;

        private readonly Assembly gameplay;
        private readonly Assembly simInterface;
        private readonly Type manager;
        private readonly object season;
        private readonly object weather;
        private readonly long hourTicks;
        private readonly Action<string> log;
        private bool started;
        private bool watching = true;
        private string state;
        private object updated;
        private bool running;
        private bool stalled;
        private long updatedAt;
        private object storm;
        private object lightning;

        // One of the two numbers is zero.
        internal LiveWeather(Assembly gameplay, Assembly simInterface, int season, int weather, long hourTicks,
            Action<string> log)
        {
            if (hourTicks < 1)
                throw new ArgumentOutOfRangeException("hourTicks");
            this.gameplay = gameplay;
            this.simInterface = simInterface;
            this.hourTicks = hourTicks;
            this.log = log;
            manager = gameplay.GetType("Sims3.Gameplay.Seasons.SeasonsManager", true);
            this.season = season == 0 ? null : Named("Season", season);
            this.weather = weather == 0 ? null : Named("Weather", weather);
            if ((this.season == null) == (this.weather == null))
                throw new ArgumentException("Expected either a season or a weather.");
            Report((this.season ?? this.weather) + " is requested with the next frame");
        }

        // Called between frames on the driver thread.
        internal void Observe(long elapsed)
        {
            if (!watching)
                return;
            try
            {
                if (!started)
                {
                    started = true;
                    if (!(bool)manager.GetProperty("Enabled", Static).GetValue(null, null))
                    {
                        watching = false;
                        Report("the game runs no seasons in this world, nothing is requested");
                        return;
                    }
                    updated = LastUpdate();
                    updatedAt = elapsed;
                    StartScriptTask();
                }
                Watch(elapsed);
            }
            catch (Exception error)
            {
                watching = false;
                Report("the weather is no longer watched: " + Unwrap(error));
            }
        }

        // The game sends events from these calls, which its scripts expect in a task.
        private void StartScriptTask()
        {
            current = this;
            var function = gameplay.GetType("Sims3.Gameplay.Function", true);
            var task = gameplay.GetType("Sims3.Gameplay.OneShotFunctionTask", true)
                .GetConstructor(new[] { function });
            var add = simInterface.GetType("Sims3.SimIFace.Simulator", true)
                .GetMethod("AddObject", new[] { typeof(object) });
            if (task == null || add == null)
                throw new MissingMethodException("Sims3.Gameplay.OneShotFunctionTask or Simulator.AddObject");
            var entry = Delegate.CreateDelegate(function, typeof(LiveWeather).GetMethod("RunTask", Static));
            add.Invoke(null, new[] { task.Invoke(new object[] { entry }) });
        }

        private static void RunTask()
        {
            var request = current;
            current = null;
            if (request == null)
                return;
            try
            {
                request.Request();
            }
            catch (Exception error)
            {
                // The game's task drops every exception without a word.
                request.Report("the call failed: " + Unwrap(error));
                throw;
            }
        }

        private void Request()
        {
            if (season != null)
            {
                Call("ForceRequestSeason", season);
                return;
            }
            float hours = (float)Tuning("kWeatherLength");
            int kind = Convert.ToInt32(weather);
            if (kind != Rain && kind != Snow)
            {
                Call("ForceRequestWeather", weather, hours);
                return;
            }
            var limits = (int[])Tuning(kind == Rain ? "kCreateStormMinMaxRainTemp" : "kCreateStormMinMaxSnowTemp");
            object heavy = Enum.Parse(simInterface.GetType(Enums + "PrecipitationIntensity", true), "Heavy");
            Call("ForceRequestWeatherWithIntensityAndTemperature", weather, heavy, hours,
                (limits[0] + limits[1]) / 2f);
        }

        private void Call(string name, params object[] arguments)
        {
            var method = manager.GetMethod(name, Array.ConvertAll(arguments, argument => argument.GetType()));
            if (method == null)
                throw new MissingMethodException(manager.FullName, name);
            method.Invoke(null, arguments);
            Report("SeasonsManager." + name + "(" + string.Join(", ", Array.ConvertAll(arguments,
                argument => Convert.ToString(argument, System.Globalization.CultureInfo.InvariantCulture))) + ") returned");
        }

        private object Tuning(string name)
        {
            return Field(gameplay.GetType("Sims3.Gameplay.Objects.Rewards.WeatherMachine", true), name, Static)
                .GetValue(null);
        }

        // Logs changes only.
        private void Watch(long elapsed)
        {
            object now = LastUpdate();
            if (!now.Equals(updated))
            {
                updated = now;
                updatedAt = elapsed;
                if (!running)
                    Report("SeasonsManager.Simulate updates the weather");
                running = true;
                stalled = false;
            }
            else if (!stalled && elapsed - updatedAt >= hourTicks)
            {
                stalled = true;
                running = false;
                Report("SeasonsManager.Simulate has not updated the weather for a game hour");
            }

            string seen = "season " + Get("CurrentSeason") + ", weather " + Get("CurrentWeather");
            foreach (string name in new[] { "IsRaining", "IsSnowing" })
            {
                var arguments = new object[1];
                if ((bool)manager.GetMethod(name, Static).Invoke(null, arguments))
                    seen += " " + arguments[0];
            }
            if (seen != state)
                Report(state = seen);
            WatchLightning();
        }

        // A rain picks the time of its next lightning when the last one is due,
        // and skips the lightning itself while it is too weak.
        private void WatchLightning()
        {
            object weatherManager = Field(manager, "mWeatherManager", Instance).GetValue(Seasons());
            object rain = Field(weatherManager.GetType(), "mCurrentEvent", Instance).GetValue(weatherManager);
            var next = rain == null ? null : rain.GetType().GetField("mNextLightningTime", Instance);
            object time = next == null ? null : next.GetValue(rain);
            if (time != null && ReferenceEquals(rain, storm) && !time.Equals(lightning)
                && (float)Get("PrecipitationIntensityValue") >= Convert.ToSingle(
                    Field(rain.GetType(), "kMinimumPrecipitationIntensityForLightning", Static).GetValue(null)))
                Report("lightning");
            storm = rain;
            lightning = time;
        }

        private object LastUpdate()
        {
            return Field(manager, "mLastUpdateTime", Instance).GetValue(Seasons());
        }

        private object Seasons()
        {
            return Field(manager, "sInstance", Static).GetValue(null);
        }

        private object Get(string name)
        {
            return manager.GetProperty(name, Static).GetValue(null, null);
        }

        private object Named(string type, int value)
        {
            object named = Enum.ToObject(simInterface.GetType(Enums + type, true), value);
            if (!Enum.IsDefined(named.GetType(), named))
                throw new ArgumentOutOfRangeException(type);
            return named;
        }

        private static FieldInfo Field(Type type, string name, BindingFlags kind)
        {
            var field = type.GetField(name, kind);
            if (field == null)
                throw new MissingFieldException(type.FullName, name);
            return field;
        }

        private static Exception Unwrap(Exception error)
        {
            var call = error as TargetInvocationException;
            return call == null || call.InnerException == null ? error : call.InnerException;
        }

        // One event is one line of the stage log.
        private void Report(string text)
        {
            log(Prefix + text.Replace("\r", "").Replace("\n", " | "));
        }
    }
}
