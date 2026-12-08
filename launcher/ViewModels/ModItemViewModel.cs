using System.Text.Json;

namespace EonRS.Launcher.ViewModels;

/// <summary>One row of the Mods page, built from a list_mods entry.</summary>
public sealed class ModItemViewModel : BindableBase
{
    private readonly Func<ModItemViewModel, bool, Task> _setEnabled;
    private bool _isEnabled;

    public ModItemViewModel(JsonElement m, Func<ModItemViewModel, bool, Task> setEnabled)
    {
        _setEnabled = setEnabled;
        Id = Str(m, "id");
        Name = Str(m, "name");
        Author = Str(m, "author");
        Version = Str(m, "version");
        Description = Str(m, "description");
        Packaging = Str(m, "packaging");
        _isEnabled = m.TryGetProperty("enabled", out var en) && en.ValueKind == JsonValueKind.True;
        Position = m.TryGetProperty("position", out var p) && p.TryGetInt32(out var pi) ? pi : 0;

        GameLabel = Str(m, "game") switch
        {
            "as" => "Alpha Sapphire",
            "or" => "Omega Ruby",
            "both" => "AS + OR",
            _ => "—",
        };
        var types = Strings(m, "types");
        TypesLabel = types.Count == 0 ? "" : string.Join(" · ", types);

        Status = Str(m, "status");
        (StatusLabel, StatusTip) = Status switch
        {
            "ready" => ("Ready", "Data and asset changes. Ready to apply once Play applies mods."),
            "needs_runtime" => ("Needs runtime", "Patches game code: waits for the eonRS runtime hook API."),
            _ => ("Invalid", "This mod has errors and cannot be enabled."),
        };

        var problems = new List<string>();
        problems.AddRange(Strings(m, "errors"));
        foreach (var d in Strings(m, "missing_dependencies"))
            problems.Add($"Missing dependency: {d}");
        if (m.TryGetProperty("dependency_problems", out var dps) && dps.ValueKind == JsonValueKind.Array)
        {
            foreach (var d in dps.EnumerateArray())
            {
                var dep = Str(d, "dependency");
                switch (Str(d, "problem"))
                {
                    case "disabled": problems.Add($"Needs {dep}, which is disabled"); break;
                    case "after": problems.Add($"Needs {dep}, which loads after it: drag {dep} above"); break;
                    case "invalid": problems.Add($"Needs {dep}, which has errors"); break;
                }
            }
        }
        Problems = problems;

        var conflicts = new List<string>();
        if (m.TryGetProperty("conflicts", out var cs) && cs.ValueKind == JsonValueKind.Array)
        {
            foreach (var c in cs.EnumerateArray())
            {
                var with = string.Join(", ", Strings(c, "with"));
                var items = Strings(c, "items");
                var count = c.TryGetProperty("count", out var n) && n.TryGetInt32(out var ni) ? ni : items.Count;
                var what = string.Join(", ", items.Take(3)) + (count > 3 ? $" and {count - 3} more" : "");
                var wins = c.TryGetProperty("wins", out var w) && w.ValueKind == JsonValueKind.True;
                conflicts.Add($"Conflicts with {with} on {what} — {(wins ? "this mod wins" : $"{Str(c, "winner")} wins")}");
            }
        }
        Conflicts = conflicts;
        Warnings = Strings(m, "warnings");
    }

    public string Id { get; }
    public string Name { get; }
    public string Author { get; }
    public string Version { get; }
    public string Description { get; }
    public string Packaging { get; }
    public string GameLabel { get; }
    public string TypesLabel { get; }
    public string Status { get; }
    public string StatusLabel { get; }
    public string StatusTip { get; }
    public int Position { get; }
    public IReadOnlyList<string> Problems { get; }
    public IReadOnlyList<string> Conflicts { get; }
    public IReadOnlyList<string> Warnings { get; }

    public bool IsValid => Status != "invalid";
    public bool IsReady => Status == "ready";
    public bool NeedsRuntime => Status == "needs_runtime";
    public bool HasProblems => Problems.Count > 0;
    public bool HasConflicts => Conflicts.Count > 0;
    public bool HasWarnings => Warnings.Count > 0;
    public string Byline => string.Join(" · ", new[]
    {
        string.IsNullOrEmpty(Author) ? "" : $"by {Author}",
        string.IsNullOrEmpty(Version) ? "" : $"v{Version}",
        Packaging == "zip" ? "zip" : "",
    }.Where(x => x.Length > 0));
    public bool HasTypes => TypesLabel.Length > 0;
    public string OrderLabel => $"{Position + 1}";

    public bool IsEnabled
    {
        get => _isEnabled;
        set
        {
            if (_isEnabled == value) return;
            _isEnabled = value;
            RaisePropertyChanged();
            _ = _setEnabled(this, value);
        }
    }

    private static string Str(JsonElement e, string key) =>
        e.TryGetProperty(key, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString() ?? "" : "";

    private static List<string> Strings(JsonElement e, string key)
    {
        var list = new List<string>();
        if (e.TryGetProperty(key, out var v) && v.ValueKind == JsonValueKind.Array)
            foreach (var x in v.EnumerateArray())
                if (x.GetString() is { } s) list.Add(s);
        return list;
    }
}

/// <summary>One card of the Mods page's Browse view, built from a hub resolved.json entry.</summary>
public sealed class HubModItemViewModel : BindableBase
{
    private string _installedVersion = "";
    private bool _isInstalling;

    public HubModItemViewModel(Services.HubMod m, IReadOnlyDictionary<string, string> warningTexts, Func<HubModItemViewModel, Task> install)
    {
        Mod = m;
        InstallCommand = new RelayCommand(() => _ = install(this), () => CanInstall);
        var types = m.Types.ToList();
        TypesLabel = string.Join(" · ", types);
        GameLabel = m.Game switch
        {
            "as" => "Alpha Sapphire",
            "or" => "Omega Ruby",
            "both" => "AS + OR",
            _ => "—",
        };
        WarningLines = m.Warnings
            .Select(k => warningTexts.TryGetValue(k, out var t) && t.Length > 0 ? t : k.Replace('_', ' '))
            .ToList();
        StatusNote = m.Status switch
        {
            "ok" => "",
            "coming_soon" => "Coming soon: no release has been published yet.",
            "bad_package" => $"Not installable: {(string.IsNullOrEmpty(m.Reason) ? "the release package is broken" : m.Reason)}",
            _ => $"Not installable ({m.Status}).",
        };
    }

    public Services.HubMod Mod { get; }
    public RelayCommand InstallCommand { get; }
    public string Id => Mod.Id;
    public string Name => string.IsNullOrEmpty(Mod.Name) ? Mod.Repo : Mod.Name;
    public string Author => Mod.Author;
    public string Version => Mod.Version;
    public string Description => Mod.Description;
    public string Repo => Mod.Repo;
    public string GameLabel { get; }
    public string TypesLabel { get; }
    public bool HasTypes => TypesLabel.Length > 0;
    public IReadOnlyList<string> WarningLines { get; }
    public bool HasWarnings => WarningLines.Count > 0;
    public bool IsAvailable => Mod.IsOk;
    public string StatusNote { get; }
    public bool HasStatusNote => StatusNote.Length > 0;
    public string Byline => string.Join(" · ", new[]
    {
        string.IsNullOrEmpty(Author) ? "" : $"by {Author}",
        string.IsNullOrEmpty(Version) ? "" : $"v{Version}",
        Mod.Size > 0 ? SizeLabel(Mod.Size) : "",
        string.IsNullOrEmpty(Mod.License) || Mod.License == "NOASSERTION" ? "" : Mod.License,
    }.Where(x => x.Length > 0));
    public string SearchText => $"{Name} {Author} {Description} {Id} {Repo}";

    private bool _isInstalled;

    /// <summary>Version of the installed mod with the same id ("" when unknown or not installed).</summary>
    public string InstalledVersion => _installedVersion;
    public bool IsInstalled => _isInstalled;

    public void SetInstalled(bool installed, string version)
    {
        _isInstalled = installed;
        _installedVersion = installed ? version : "";
        RaisePropertyChanged(nameof(InstalledVersion));
        RaisePropertyChanged(nameof(IsInstalled));
        RaisePropertyChanged(nameof(HasUpdate));
        RaisePropertyChanged(nameof(InstalledLabel));
        RaiseActionChanged();
    }
    public bool HasUpdate => IsAvailable && _installedVersion.Length > 0 && Version.Length > 0
        && Services.ModHubClient.CompareVersions(Version, _installedVersion) > 0;
    public string InstalledLabel => !IsInstalled ? "" : HasUpdate ? $"Installed v{_installedVersion} · update available" : "Installed";

    public bool IsInstalling
    {
        get => _isInstalling;
        set { if (SetProperty(ref _isInstalling, value)) RaiseActionChanged(); }
    }
    public bool CanInstall => IsAvailable && !_isInstalling && (!IsInstalled || HasUpdate);
    public string ActionLabel => _isInstalling ? "Installing…" : HasUpdate ? $"Update to v{Version}" : IsInstalled ? "Installed" : "Install";

    private void RaiseActionChanged()
    {
        RaisePropertyChanged(nameof(CanInstall));
        RaisePropertyChanged(nameof(ActionLabel));
        InstallCommand.RaiseCanExecuteChanged();
    }

    public static string SizeLabel(long bytes) =>
        bytes >= 1024 * 1024 ? $"{bytes / (1024.0 * 1024.0):0.#} MB" : $"{Math.Max(1, bytes / 1024)} KB";
}
