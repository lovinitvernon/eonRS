using System.IO;

namespace EonRS.Launcher.Services;

public static class RepositoryLocator
{
    public static string? TryFindRoot()
    {
        foreach (var start in new[] { Environment.CurrentDirectory, AppContext.BaseDirectory })
        {
            var directory = new DirectoryInfo(start);
            while (directory is not null)
            {
                if (File.Exists(Path.Combine(directory.FullName, "Cargo.toml"))
                    && Directory.Exists(Path.Combine(directory.FullName, "crates", "eonrs-cli")))
                    return directory.FullName;
                directory = directory.Parent;
            }
        }
        return null;
    }

    public static string FindRoot() =>
        TryFindRoot() ?? throw new DirectoryNotFoundException("Cannot locate the eonRS repository (Cargo.toml).");

    public static string? FindCliExecutable(string root)
    {
        var target = WorkPaths.CargoTargetDir(root);
        var candidates = new[]
        {
            Path.Combine(AppContext.BaseDirectory, "eonrs-cli.exe"),
            Path.Combine(target, "release", "eonrs-cli.exe"),
            Path.Combine(target, "debug", "eonrs-cli.exe"),
            Path.Combine(root, "target", "release", "eonrs-cli.exe"),
            Path.Combine(root, "target", "debug", "eonrs-cli.exe"),
        };
        return candidates.FirstOrDefault(File.Exists);
    }

    public static string? FindBootExecutable(string? root)
    {
        var adjacent = Path.Combine(AppContext.BaseDirectory, "eonrs-boot.exe");
        return File.Exists(adjacent) ? adjacent : FindRepositoryBootExecutable(root);
    }

    public static string? FindRepositoryBootExecutable(string? root)
    {
        if (string.IsNullOrEmpty(root))
            return null;
        var executable = Path.Combine(WorkPaths.CargoTargetDir(root), "release", "eonrs-boot.exe");
        return File.Exists(executable) ? executable : null;
    }
}
