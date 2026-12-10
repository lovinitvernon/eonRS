using System.IO;
using System.Text.RegularExpressions;

namespace EonRS.Launcher.Services;

/// <summary>Where eonRS keeps its working files. Mirrors <c>eonrs_loader::paths</c>:
/// caches, prepared data and temp files go under <c>EONRS_WORK_DIR</c>, else
/// <c>%TEMP%\eonRS</c>. <c>EONRS_DATA_DIR</c> overrides the data folder.</summary>
public static class WorkPaths
{
    public const string WorkDirEnv = "EONRS_WORK_DIR";
    public const string DataDirEnv = "EONRS_DATA_DIR";

    /// <summary>Root for builds, caches, reports and temp files.</summary>
    public static string WorkDir
    {
        get
        {
            var env = Environment.GetEnvironmentVariable(WorkDirEnv);
            if (!string.IsNullOrWhiteSpace(env))
                return env.Trim();
            return Path.Combine(Path.GetTempPath(), "eonRS");
        }
    }

    /// <summary>Default prepared-data folder (holds <c>as-v1.4</c> and <c>system\shared_font.bin</c>):
    /// <c>EONRS_DATA_DIR</c>, else <c>&lt;work&gt;\data</c>; an existing legacy
    /// <c>%LOCALAPPDATA%\eonRS\data</c> is used only while <c>&lt;work&gt;\data</c> does not exist.</summary>
    public static string DefaultDataDir
    {
        get
        {
            var env = Environment.GetEnvironmentVariable(DataDirEnv);
            if (!string.IsNullOrWhiteSpace(env))
                return env.Trim();
            var data = Path.Combine(WorkDir, "data");
            if (string.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable(WorkDirEnv)) && !Directory.Exists(data))
            {
                var legacy = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "eonRS", "data");
                if (Directory.Exists(legacy))
                    return legacy;
            }
            return data;
        }
    }

    /// <summary>Cargo's target directory for the repository: <c>CARGO_TARGET_DIR</c>, then
    /// <c>[build] target-dir</c> in the gitignored <c>.cargo/config.local.toml</c>, then in
    /// <c>.cargo/config.toml</c>, then <c>&lt;root&gt;\target</c>.</summary>
    public static string CargoTargetDir(string root)
    {
        var env = Environment.GetEnvironmentVariable("CARGO_TARGET_DIR");
        if (!string.IsNullOrWhiteSpace(env))
            return Path.GetFullPath(env.Trim(), root);
        foreach (var name in new[] { "config.local.toml", "config.toml" })
        {
            var config = Path.Combine(root, ".cargo", name);
            if (!File.Exists(config))
                continue;
            var m = Regex.Match(File.ReadAllText(config), @"(?m)^\s*target-dir\s*=\s*(?:'([^']*)'|""([^""]*)"")");
            if (m.Success)
            {
                var dir = m.Groups[1].Success ? m.Groups[1].Value : m.Groups[2].Value.Replace(@"\\", @"\");
                return Path.GetFullPath(dir, root);
            }
        }
        return Path.Combine(root, "target");
    }
}
