using System.IO;
using System.Text.RegularExpressions;

namespace EonRS.Launcher.Services;

/// <summary>Where eonRS keeps its working files. Mirrors <c>eonrs_loader::paths</c>:
/// caches, builds, prepared data and temp files go under <c>E:\Temp\eonRS</c> when the
/// E: drive exists, never C:. <c>EONRS_WORK_DIR</c> and <c>EONRS_DATA_DIR</c> override it.</summary>
public static class WorkPaths
{
    public const string WorkDirEnv = "EONRS_WORK_DIR";
    public const string DataDirEnv = "EONRS_DATA_DIR";
    public const string PreferredWorkDir = @"E:\Temp\eonRS";

    /// <summary>Root for builds, caches, reports and temp files.</summary>
    public static string WorkDir
    {
        get
        {
            var env = Environment.GetEnvironmentVariable(WorkDirEnv);
            if (!string.IsNullOrWhiteSpace(env))
                return env.Trim();
            if (Directory.Exists(Path.GetPathRoot(PreferredWorkDir)))
                return PreferredWorkDir;
            return Path.Combine(Path.GetTempPath(), "eonRS");
        }
    }

    /// <summary>Default prepared-data folder (holds <c>as-v1.4</c> and <c>system\shared_font.bin</c>).</summary>
    public static string DefaultDataDir
    {
        get
        {
            var env = Environment.GetEnvironmentVariable(DataDirEnv);
            if (!string.IsNullOrWhiteSpace(env))
                return env.Trim();
            if (!string.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable(WorkDirEnv))
                || Directory.Exists(Path.GetPathRoot(PreferredWorkDir)))
                return Path.Combine(WorkDir, "data");
            return Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "eonRS", "data");
        }
    }

    /// <summary>Cargo's target directory for the repository: <c>CARGO_TARGET_DIR</c>, then
    /// <c>[build] target-dir</c> in <c>.cargo/config.toml</c>, then <c>&lt;root&gt;\target</c>.</summary>
    public static string CargoTargetDir(string root)
    {
        var env = Environment.GetEnvironmentVariable("CARGO_TARGET_DIR");
        if (!string.IsNullOrWhiteSpace(env))
            return Path.GetFullPath(env.Trim(), root);
        var config = Path.Combine(root, ".cargo", "config.toml");
        if (File.Exists(config))
        {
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
