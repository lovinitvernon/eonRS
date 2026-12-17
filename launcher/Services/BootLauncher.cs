using System.Diagnostics;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using EonRS.Launcher.Properties;

namespace EonRS.Launcher.Services;

public sealed record BootLaunchOptions(
    string? DumpDir,
    bool UseGpu,
    bool MuteAudio,
    int WindowScale,
    string ScreenLayout,
    bool Fullscreen,
    bool DevMode,
    bool DevRecord,
    bool BuildBeforeLaunch,
    string? InputScript,
    ulong? RenderFromVblank,
    string? RomFsOverlay,
    string? ExtraArgs);

public sealed record BootRunResult(int ExitCode, string? SavedReplayLine, string? ErrorSummary);

/// <summary>Builds and launches <c>eonrs-boot</c> (live window, dev-record sessions, and
/// checkpoint verification) while streaming output lines back to the launcher.</summary>
public sealed class BootLauncher : IDisposable
{
    private readonly object _lock = new();
    private Process? _active;

    public bool IsRunning
    {
        get
        {
            lock (_lock)
                return _active is { HasExited: false };
        }
    }

    public void StopActive()
    {
        Process? proc;
        lock (_lock)
            proc = _active;
        if (proc is null) return;
        try
        {
            if (!proc.HasExited)
                proc.Kill(entireProcessTree: true);
        }
        catch { }
    }

    public async Task<int> BuildAsync(bool devFeatures, Action<string> onOutput, CancellationToken ct = default)
    {
        var root = RepositoryLocator.TryFindRoot()
            ?? throw new InvalidOperationException("Cannot locate the eonRS repository (Cargo.toml) to build eonrs-boot.");
        var feature = devFeatures ? "dev" : "window";
        var args = new[] { "build", "--release", "-p", "eonrs-boot", "--features", feature };
        onOutput($"> cargo {string.Join(' ', args)}");
        var res = await RunProcessAsync("cargo", args, root, onOutput, ct).ConfigureAwait(false);
        return res.ExitCode;
    }

    public async Task<BootRunResult> LaunchAsync(
        BootLaunchOptions options,
        Action<string> onOutput,
        Action<string> onPhase,
        CancellationToken ct = default,
        Action<string>? onBuildFingerprint = null)
    {
        var root = RepositoryLocator.TryFindRoot();
        var bootExe = RepositoryLocator.FindBootExecutable(root);

        var needsBuild = options.DevMode && (options.BuildBeforeLaunch || bootExe is null);
        if (needsBuild)
        {
            if (root is null)
            {
                if (bootExe is null)
                    throw new InvalidOperationException("eonrs-boot.exe was not found next to the launcher and no repository is present to build it.");
            }
            else
            {
                onPhase(options.DevMode ? "Building eonrs-boot (dev)…" : "Building eonrs-boot…");
                var code = await BuildAsync(options.DevMode, onOutput, ct).ConfigureAwait(false);
                if (code != 0)
                    return new BootRunResult(code, null, $"cargo build failed (exit code {code}).");
                bootExe = RepositoryLocator.FindRepositoryBootExecutable(root);
            }
        }

        if (bootExe is null)
            throw new InvalidOperationException(MissingBootMessage);

        if (onBuildFingerprint is not null)
        {
            await using var executable = File.OpenRead(bootExe);
            var fingerprint = await SHA256.HashDataAsync(executable, ct).ConfigureAwait(false);
            onBuildFingerprint(Convert.ToHexString(fingerprint).ToLowerInvariant());
        }

        var workDir = root ?? AppContext.BaseDirectory;
        if (!options.DevMode)
        {
            onPhase("Checking native player build.");
            var check = await RunProcessAsync(bootExe, ["--check-player-build"], workDir, onOutput, ct)
                .ConfigureAwait(false);
            if (check.ExitCode != 0)
                return new BootRunResult(check.ExitCode, null, IncompatibleBootMessage);
        }

        var args = new List<string>
        {
            "--window", "--window-scale",
            options.WindowScale.ToString(System.Globalization.CultureInfo.InvariantCulture),
        };
        if (options.Fullscreen)
            args.Add("--fullscreen");
        if (options.ScreenLayout != "stacked")
        {
            args.Add("--screen-layout");
            args.Add(options.ScreenLayout);
        }
        if (options.MuteAudio)
            args.Add("--mute");
        if (!options.DevMode)
        {
            args.Add("--player-save");
            args.Add(SettingsStore.PlayerSavePath);
        }
        if (options.UseGpu)
            args.Add("--gpu");
        if (options.RomFsOverlay is { } overlay)
        {
            args.Add("--romfs-overlay");
            args.Add(overlay);
        }
        if (options.DevMode && options.DevRecord)
            args.Add("--dev-record");
        if (!string.IsNullOrWhiteSpace(options.DumpDir))
        {
            args.Add("--orig");
            args.Add(options.DumpDir.Trim());
        }
        if (!string.IsNullOrWhiteSpace(options.InputScript))
        {
            args.Add("--input-script");
            args.Add(ResolveScriptPath(options.InputScript.Trim(), root));
        }
        if (options.RenderFromVblank is { } vblank && vblank > 0)
        {
            args.Add("--render-from-vblank");
            args.Add(vblank.ToString(System.Globalization.CultureInfo.InvariantCulture));
        }
        if (!string.IsNullOrWhiteSpace(options.ExtraArgs))
            args.AddRange(SplitArgs(options.ExtraArgs));

        onPhase(options.DevMode && options.DevRecord
            ? "Running eonrs-boot (REC)…"
            : "Running eonrs-boot…");
        onOutput($"> {Path.GetFileName(bootExe)} {FormatArgsForLog(args)}");

        return await RunProcessAsync(bootExe, args, workDir, onOutput, ct).ConfigureAwait(false);
    }

    public async Task<BootRunResult> VerifyCheckpointsAsync(
        string replayPath,
        string? dumpDir,
        bool useGpu,
        bool buildBeforeRun,
        Action<string> onOutput,
        Action<string> onPhase,
        CancellationToken ct = default)
    {
        var root = RepositoryLocator.TryFindRoot();
        var bootExe = RepositoryLocator.FindBootExecutable(root);

        if ((buildBeforeRun || bootExe is null) && root is not null)
        {
            onPhase("Building eonrs-boot (dev)…");
            var code = await BuildAsync(devFeatures: true, onOutput, ct).ConfigureAwait(false);
            if (code != 0)
                return new BootRunResult(code, null, $"cargo build failed (exit code {code}).");
            bootExe = RepositoryLocator.FindRepositoryBootExecutable(root);
        }

        if (bootExe is null)
            throw new InvalidOperationException("eonrs-boot.exe was not found.");

        var args = new List<string>
        {
            "--verify-checkpoints",
            ResolveScriptPath(replayPath.Trim(), root),
        };
        if (useGpu)
            args.Add("--gpu");
        if (!string.IsNullOrWhiteSpace(dumpDir))
        {
            args.Add("--orig");
            args.Add(dumpDir.Trim());
        }

        var workDir = root ?? AppContext.BaseDirectory;
        onPhase("Verifying replay checkpoints…");
        onOutput($"> {Path.GetFileName(bootExe)} {FormatArgsForLog(args)}");
        return await RunProcessAsync(bootExe, args, workDir, onOutput, ct).ConfigureAwait(false);
    }

    /// <summary>Lists replay files under <c>&lt;repo&gt;/replays</c> and <c>replays/auto</c>,
    /// newest auto-replays first after the curated replays.</summary>
    public static IReadOnlyList<string> DiscoverReplays(string? root)
    {
        if (string.IsNullOrEmpty(root))
            return [];
        var list = new List<string>();
        var replaysDir = Path.Combine(root, "replays");
        if (Directory.Exists(replaysDir))
        {
            foreach (var f in Directory.GetFiles(replaysDir, "*.txt", SearchOption.TopDirectoryOnly)
                         .OrderBy(Path.GetFileName, StringComparer.OrdinalIgnoreCase))
            {
                var name = Path.GetFileName(f);
                if (name.Equals("manifest.txt", StringComparison.OrdinalIgnoreCase))
                    continue;
                list.Add(Path.GetRelativePath(root, f));
            }
        }
        var autoDir = Path.Combine(replaysDir, "auto");
        if (Directory.Exists(autoDir))
        {
            foreach (var f in Directory.GetFiles(autoDir, "*.txt", SearchOption.TopDirectoryOnly)
                         .OrderByDescending(Path.GetFileName, StringComparer.OrdinalIgnoreCase))
            {
                list.Add(Path.GetRelativePath(root, f));
            }
        }
        return list;
    }

    public static IReadOnlyList<string> SplitArgs(string commandLine)
    {
        var result = new List<string>();
        var current = new StringBuilder();
        var inQuotes = false;
        foreach (var ch in commandLine)
        {
            if (ch == '"')
            {
                inQuotes = !inQuotes;
            }
            else if (char.IsWhiteSpace(ch) && !inQuotes)
            {
                if (current.Length > 0)
                {
                    result.Add(current.ToString());
                    current.Clear();
                }
            }
            else
            {
                current.Append(ch);
            }
        }
        if (current.Length > 0)
            result.Add(current.ToString());
        return result;
    }

    private static string ResolveScriptPath(string path, string? root)
    {
        if (Path.IsPathRooted(path) || string.IsNullOrEmpty(root))
            return path;
        return Path.Combine(root, path);
    }

    private static string FormatArgsForLog(IEnumerable<string> args) =>
        string.Join(' ', args.Select(a => a.Contains(' ') ? $"\"{a}\"" : a));

    private async Task<BootRunResult> RunProcessAsync(
        string fileName,
        IEnumerable<string> args,
        string workingDirectory,
        Action<string> onOutput,
        CancellationToken ct)
    {
        var startInfo = new ProcessStartInfo
        {
            FileName = fileName,
            WorkingDirectory = workingDirectory,
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            StandardOutputEncoding = new UTF8Encoding(false),
            StandardErrorEncoding = new UTF8Encoding(false),
        };
        startInfo.Environment[WorkPaths.DataDirEnv] = SettingsStore.EffectiveDataFolder;
        foreach (var a in args)
            startInfo.ArgumentList.Add(a);

        using var process = new Process { StartInfo = startInfo, EnableRaisingEvents = true };
        if (!process.Start())
            throw new InvalidOperationException($"Could not start {fileName}.");

        lock (_lock)
            _active = process;

        string? savedReplayLine = null;
        string? lastErrorLine = null;

        void HandleLine(string? line)
        {
            if (line is null) return;
            if (line.Contains("dev-record: replay saved to", StringComparison.OrdinalIgnoreCase))
                savedReplayLine = line.Trim();
            else if (line.Contains("error:", StringComparison.OrdinalIgnoreCase)
                     || line.Contains("unknown argument", StringComparison.OrdinalIgnoreCase)
                     || line.Contains("fault", StringComparison.OrdinalIgnoreCase))
                lastErrorLine = line.Trim();
            onOutput(line);
        }

        var stdoutTask = Task.Run(async () =>
        {
            try
            {
                while (await process.StandardOutput.ReadLineAsync().ConfigureAwait(false) is { } line)
                    HandleLine(line);
            }
            catch { }
        }, CancellationToken.None);

        var stderrTask = Task.Run(async () =>
        {
            try
            {
                while (await process.StandardError.ReadLineAsync().ConfigureAwait(false) is { } line)
                    HandleLine(line);
            }
            catch { }
        }, CancellationToken.None);

        try
        {
            await process.WaitForExitAsync(ct).ConfigureAwait(false);
            await Task.WhenAll(stdoutTask, stderrTask).ConfigureAwait(false);
            return new BootRunResult(process.ExitCode, savedReplayLine, lastErrorLine);
        }
        finally
        {
            lock (_lock)
            {
                if (ReferenceEquals(_active, process))
                    _active = null;
            }
        }
    }

    public void Dispose() { }

    public const string MissingBootMessage =
        "Install a native eonrs-boot.exe next to the Launcher. See the README for the local build steps.";
    private const string IncompatibleBootMessage =
        "This executable is not a compatible player build. Build a current local player package as described in the README.";
}
