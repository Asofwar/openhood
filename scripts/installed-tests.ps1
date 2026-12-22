<#
.SYNOPSIS
Runs the ignored tests that need the installed game, each in its own process.
.DESCRIPTION
Builds the native stubs, oh-scriptcore as a DLL and every test binary, then starts each
ignored test with the environment it needs. Neither the installation nor the save is
written. See docs/installed-tests.md.
.EXAMPLE
.\scripts\installed-tests.ps1 -Output D:\Temp\installed-tests
#>
param(
    # Work directory for builds, stubs, logs and results. Keep it outside the repository.
    [Parameter(Mandatory)][string]$Output,
    # Only tests whose "binary path::to::test" matches this regular expression.
    [string]$Filter = '.',
    [ValidateRange(1, 16)][int]$Jobs = 4,
    [ValidateRange(1, 64)][int]$BuildJobs = 8,
    [int]$TimeoutSeconds = 600,
    # Use the binaries of the previous run in the same work directory.
    [switch]$NoBuild
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
New-Item -ItemType Directory -Path $Output -Force | Out-Null
$Output = (Resolve-Path -LiteralPath $Output).Path

function Get-Setting([string]$Name) {
    $value = [Environment]::GetEnvironmentVariable($Name)
    if (!$value) { throw "Set $Name (docs/installed-tests.md)." }
    if (!(Test-Path -LiteralPath $value)) { throw "$Name points to a missing path: $value" }
    (Resolve-Path -LiteralPath $value).Path
}

$game = Get-Setting 'OPENHOOD_GAME_DIR'
$monoDir = Get-Setting 'OPENHOOD_MONO_DIR'
$cecil = Get-Setting 'OPENHOOD_MONO_CECIL'
$user = Get-Setting 'OPENHOOD_USER_DIR'
$save = Get-Setting 'OPENHOOD_BOOT_SAVE'
$overlay = Get-Setting 'OPENHOOD_SCRIPT_OVERLAY'
$aurora = Join-Path $user 'InstalledWorlds/Aurora Skies.world'
if (!(Test-Path -LiteralPath $aurora)) { throw "Missing $aurora" }
$nhd = Get-ChildItem -LiteralPath $save -Filter 'Aurora Skies_*.nhd' | Select-Object -First 1 -ExpandProperty FullName
if (!$nhd) { throw "No Aurora Skies world in $save" }
$bin = Join-Path $Output 'bin'
$stock = Join-Path $Output 'stubs'
$modded = Join-Path $Output 'stubs-overlay'
$library = Join-Path $bin 'oh_scriptcore.dll'

# A test inherits only these OPENHOOD_* variables.
$common = @{
    OPENHOOD_GAME_DIR = $game; OPENHOOD_USER_DIR = $user; OPENHOOD_BOOT_SAVE = $save
    OPENHOOD_TEST_SAVE_WORLD = $nhd; OPENHOOD_SAVED_LOT_NHD = $nhd; OPENHOOD_SAVED_LOT_PACKAGE = $nhd
    OPENHOOD_TEST_NHD = $nhd; OPENHOOD_TEST_ROUTE_WORLD = $nhd
    OPENHOOD_TEST_WORLD = $aurora; OPENHOOD_TEST_INSTALLED_WORLD = $aurora
    OPENHOOD_TEST_ROUTE_LOT = '12566732155052952208'; OPENHOOD_TEST_ROUTE_POINT = '1127.0715,1674.6195,0'
    OPENHOOD_TEST_LOT = 'AE66005049690AF0'; OPENHOOD_DETAIL_LOTS = 'AE66005049690A90 AE66005049690820'
    OPENHOOD_MONO_DIR = $monoDir; OPENHOOD_MONO_CECIL = $cecil
    OPENHOOD_MONO_COMPAT = (Join-Path $bin 'oh-compat.dll')
    OPENHOOD_NATIVE_LIBRARY = $library; OPENHOOD_NATIVE_ALIASES = (Join-Path $stock 'native_aliases.tsv')
}
# The stock assemblies cannot restore the saved tasks of a modded save.
$withoutSave = @{ OPENHOOD_BOOT_SAVE = $null }
$withoutProfile = @{ OPENHOOD_USER_DIR = $null }
$special = @{
    replacements_match_original_methods = $withoutSave
    opens_installed_application_assemblies_from_memory = $withoutSave
    installed_imports_bind_to_rust_and_emit_a_trace = $withoutSave
    installed_task_sleeps_and_resumes_on_its_worker = $withoutSave
    completed_gpu_frame_reaches_installed_scriptcore_callback = @{
        OPENHOOD_SCRIPT_OVERLAY = $overlay
        OPENHOOD_NATIVE_ALIASES = (Join-Path $modded 'native_aliases.tsv')
    }
    sim_outfit_uses_the_installed_palette_only_for_legacy_colors = $withoutProfile
    sim_outfit_installed_versions_use_the_same_resource_queries = $withoutProfile
    installed_catalog_and_defaults_reach_a_new_in_memory_outfit = $withoutProfile
    installed_lot_exits_resolve_to_world_vertices = @{ OPENHOOD_TEST_ROUTE_WORLD = $aurora }
}
$skip = @{
    captures_each_original_cue_on_the_default_render_endpoint = 'plays sound on the default output'
    installed_boot_reaches_original_gameflow_and_post_init = 'boots the game scripts'
    installed_boot_indexes_the_world_requested_by_original_scripts = 'boots the game scripts'
    installed_boot_exports_mono_profile = 'boots the game scripts'
    captures_a_synthetic_session_in_the_isolated_mono_host = 'needs the Tracy tools and a tracy build'
    restored_clock_matches_its_saved_record = 'needs a boot log'
    saved_monotone_reads_save_versions_and_base_world_distance_model = 'needs the Monotone save'
    menu_actor_moves_without_reloading_the_model = 'needs menu camera values'
    replays_traced_plans = 'needs a list of traced route plans'
    traced_plans_find_a_lane_at_their_platforms = 'needs a list of traced route plans'
    a_lost_device_closes_the_window_before_egui_can_panic = 'forces the loss of a GPU device'
    a_lost_device_is_replaced_and_the_next_loss_waits = 'forces the loss of a GPU device'
    a_session_goes_on_in_a_new_window_after_a_device_loss = 'forces the loss of a GPU device'
    a_minimised_session_loses_two_devices_and_stays_minimised = 'forces the loss of a GPU device'
    an_unseen_window_leaves_a_lost_device_and_the_game_goes_on = 'forces the loss of a GPU device'
    a_saved_lot_is_drawn_again_after_a_device_loss = 'forces the loss of a GPU device'
}

function Invoke-Logged([string]$Name, [string]$Command) {
    $started = Get-Date
    # cmd keeps native stderr out of PowerShell's error stream.
    cmd /d /c "$Command 2> `"$Output\$Name.log`""
    if ($LASTEXITCODE) {
        Get-Content -LiteralPath "$Output\$Name.log" -Tail 40 | Out-Host
        throw "$Name failed with code $LASTEXITCODE"
    }
    Write-Host ('{0}: {1:n0} s' -f $Name, ((Get-Date) - $started).TotalSeconds)
}

function Build-All {
    New-Item -ItemType Directory -Path $bin -Force | Out-Null
    $mono = Join-Path $monoDir 'bin/mono.exe'
    $compat = Join-Path $bin 'oh-compat.dll'
    $sources = Get-ChildItem -LiteralPath (Join-Path $repo 'compat/oh-compat') -Filter '*.cs' |
        Where-Object Name -NotMatch 'Tests\.cs$' | ForEach-Object { "`"$($_.FullName)`"" }
    Invoke-Logged 'build-compat' ("`"$mono`" `"$monoDir\lib\mono\4.5\mcs.exe`" -sdk:4.5 -langversion:5 -warnaserror " +
        "-target:library `"-r:$cecil`" `"-out:$compat`" $sources")
    Invoke-Logged 'build-tests' ("cargo test --workspace --exclude oh-scriptcore --locked --no-run " +
        "--message-format=json > `"$bin\tests.json`"")
    $inspect = Join-Path $env:CARGO_TARGET_DIR 'debug/s3inspect.exe'
    $env:OPENHOOD_MONO_DIR = $monoDir
    foreach ($directory in $stock, $modded) {
        if (Test-Path -LiteralPath $directory) { Remove-Item -LiteralPath $directory -Recurse -Force }
        if ($directory -eq $modded) { $env:OPENHOOD_SCRIPT_OVERLAY = $overlay }
        Invoke-Logged (Split-Path -Leaf $directory) ("`"$inspect`" native-stubs `"$game`" --cecil `"$cecil`" " +
            "--compat `"$compat`" --output-dir `"$directory`"")
    }
    $env:OPENHOOD_SCRIPT_OVERLAY = $null
    $env:OPENHOOD_NATIVE_STUBS = Join-Path $stock 'native_stubs.rs'
    $env:OPENHOOD_NATIVE_ALIASES = Join-Path $stock 'native_aliases.tsv'
    Invoke-Logged 'build-scriptcore' ("cargo test -p oh-scriptcore --lib --locked --no-run " +
        "--message-format=json > `"$bin\scriptcore.json`"")
    Invoke-Logged 'build-library' ('cargo rustc -p oh-scriptcore --lib --locked --crate-type cdylib ' +
        "-- -A linker_messages > `"$Output\library.txt`"")
    Copy-Item -LiteralPath (Join-Path $env:CARGO_TARGET_DIR 'debug/oh_scriptcore.dll') -Destination $library -Force
}

function Get-IgnoredTests {
    foreach ($file in 'tests.json', 'scriptcore.json') {
        foreach ($line in [IO.File]::ReadLines((Join-Path $bin $file))) {
            if (!$line.StartsWith('{"reason":"compiler-artifact"')) { continue }
            $artifact = $line | ConvertFrom-Json
            if (!$artifact.executable -or !$artifact.profile.test) { continue }
            foreach ($row in & $artifact.executable --list --ignored --format terse) {
                if ($row -notmatch '^(.+): test$') { continue }
                $path = $Matches[1]
                if ("$($artifact.target.name) $path" -notmatch $Filter) { continue }
                [pscustomobject]@{
                    Binary = $artifact.target.name; Path = $path; Name = ($path -split '::')[-1]
                    Program = $artifact.executable; Directory = Split-Path -Parent $artifact.manifest_path
                }
            }
        }
    }
}

function Start-Test($Test, [int]$Number) {
    $work = Join-Path $Output "work/$Number"
    New-Item -ItemType Directory -Path $work -Force | Out-Null
    $log = Join-Path $Output "logs/$($Test.Binary).$($Test.Name).txt"
    $start = New-Object Diagnostics.ProcessStartInfo 'cmd.exe'
    $start.Arguments = "/d /c `"`"$($Test.Program)`" $($Test.Path) --exact --ignored --nocapture > `"$log`" 2>&1`""
    $start.WorkingDirectory = $Test.Directory
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $variables = @{} + $common
    $variables.OPENHOOD_BOOT_SCRATCH = $work
    $variables.OPENHOOD_TEST_FRAME_OUTPUT = $work
    $variables.TEMP = $work
    $variables.TMP = $work
    if ($special.ContainsKey($Test.Name)) {
        foreach ($entry in $special[$Test.Name].GetEnumerator()) { $variables[$entry.Key] = $entry.Value }
    }
    foreach ($entry in $variables.GetEnumerator()) {
        if ($entry.Value) { $start.EnvironmentVariables[$entry.Key] = $entry.Value }
        else { $start.EnvironmentVariables.Remove($entry.Key) }
    }
    [pscustomobject]@{
        Test = $Test; Log = $log; Work = $work; Started = Get-Date
        Process = [Diagnostics.Process]::Start($start)
    }
}

function Complete-Test($Run) {
    $seconds = ((Get-Date) - $Run.Started).TotalSeconds
    $status = 'TIMEOUT'
    if ($Run.Process.HasExited) {
        $passed = $Run.Process.ExitCode -eq 0 -and
            (Select-String -LiteralPath $Run.Log -Pattern 'test result: ok\. 1 passed' -Quiet)
        $status = if ($passed) { 'PASS' } else { 'FAIL' }
    } else {
        # The tree holds only this test and its children.
        cmd /d /c "taskkill /T /F /PID $($Run.Process.Id) > nul 2>&1"
        $Run.Process.WaitForExit()
    }
    Remove-Item -LiteralPath $Run.Work -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host ('{0,-7} {1,6:n1} s  {2} {3}' -f $status, $seconds, $Run.Test.Binary, $Run.Test.Path)
    [pscustomobject]@{
        Status = $status; Seconds = [math]::Round($seconds, 1)
        Binary = $Run.Test.Binary; Test = $Run.Test.Path; Note = $Run.Log
    }
}

$saved = @{}
Get-ChildItem Env: | Where-Object { $_.Name -match '^(OPENHOOD_|CARGO_)' } | ForEach-Object { $saved[$_.Name] = $_.Value }
Push-Location $repo
$running = New-Object Collections.ArrayList
try {
    Get-ChildItem Env:OPENHOOD_* | Remove-Item
    $env:CARGO_TARGET_DIR = Join-Path $Output 'target'
    $env:CARGO_BUILD_JOBS = "$BuildJobs"
    # Unoptimized decoders and renderers would make the run several times longer.
    $env:CARGO_PROFILE_DEV_OPT_LEVEL = '2'
    $env:CARGO_INCREMENTAL = '0'
    if (!$NoBuild) { Build-All }

    foreach ($name in 'logs', 'work') {
        $directory = Join-Path $Output $name
        if (Test-Path -LiteralPath $directory) { Remove-Item -LiteralPath $directory -Recurse -Force }
        New-Item -ItemType Directory -Path $directory | Out-Null
    }
    $started = Get-Date
    $queue = New-Object Collections.Queue
    $results = @(
        foreach ($test in Get-IgnoredTests) {
            if (!$skip.ContainsKey($test.Name)) { $queue.Enqueue($test); continue }
            [pscustomobject]@{
                Status = 'SKIP'; Seconds = 0; Binary = $test.Binary; Test = $test.Path; Note = $skip[$test.Name]
            }
        }
        $number = 0
        while ($queue.Count -or $running.Count) {
            while ($queue.Count -and $running.Count -lt $Jobs) {
                $number++
                [void]$running.Add((Start-Test $queue.Dequeue() $number))
            }
            foreach ($run in @($running)) {
                $late = ((Get-Date) - $run.Started).TotalSeconds -gt $TimeoutSeconds
                if (!$run.Process.HasExited -and !$late) { continue }
                $running.Remove($run)
                Complete-Test $run
            }
            Start-Sleep -Milliseconds 100
        }
    )
    $results | Export-Csv -LiteralPath (Join-Path $Output 'results.csv') -NoTypeInformation -Encoding UTF8
    $counts = $results | Group-Object Status | ForEach-Object { "$($_.Name) $($_.Count)" }
    Write-Host ('{0}; {1:n0} s; {2}' -f ($counts -join ', '), ((Get-Date) - $started).TotalSeconds,
        (Join-Path $Output 'results.csv'))
    $failed = @($results | Where-Object { $_.Status -in 'FAIL', 'TIMEOUT' })
} finally {
    # An interrupted run leaves no test behind.
    foreach ($run in $running) {
        if (!$run.Process.HasExited) { cmd /d /c "taskkill /T /F /PID $($run.Process.Id) > nul 2>&1" }
    }
    Get-ChildItem Env: | Where-Object { $_.Name -match '^(OPENHOOD_|CARGO_)' } | Remove-Item
    foreach ($entry in $saved.GetEnumerator()) { [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value) }
    Pop-Location
}
if ($failed) { exit 1 }
