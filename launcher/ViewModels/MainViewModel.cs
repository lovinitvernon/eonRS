using System.Collections.ObjectModel;
using System.Diagnostics;
using System.IO;
using System.Text.Json;
using System.Windows.Input;
using EonRS.Launcher.Properties;
using EonRS.Launcher.Services;
using Microsoft.Win32;

namespace EonRS.Launcher.ViewModels;

public sealed record ReleaseNoteCard(string Version, string Date, string Summary, IReadOnlyList<string> Items);

public sealed class MainViewModel : BindableBase, IAsyncDisposable
{
    private readonly BridgeClient _bridge = new();
    private string _selectedPage = "home";
    private string _selectedEdition = SettingsStore.SelectedEdition;
    private string _baseGamePath = SettingsStore.BaseGamePath;
    private string _updateFilePath = SettingsStore.UpdateFilePath;
    private string _dumpFolder = SettingsStore.DumpFolder;
    private string _themeId = ThemePalette.Normalize(SettingsStore.ThemeId);
    private string _resolutionScale = SettingsStore.ResolutionScale;
    private string _screenLayout = SettingsStore.ScreenLayout;
    private string _windowMode = SettingsStore.WindowMode;
    private string _presentationFilter = SettingsStore.PresentationFilter;
    private bool _experimentalWidescreen = SettingsStore.ExperimentalWidescreen;

    private bool _isDumpValid;
    private bool _isBusy;
    private string _statusHeadline = "Connecting to eonrs-cli…";
    private string _statusDetail = "Checking dump folder and static-recompilation status.";
    private string _versionLabel = "v0.1.0";
    private string _setupFeedback = "";
    private string _modsFolder = SettingsStore.ModsFolder;
    private string _modsSummary = "Loading mods…";
    private string _modsFeedback = "";
    private bool _modsHaveIssues;

    public MainViewModel()
    {
        ThemePalette.Apply(_themeId);

        SelectHomeCommand = new RelayCommand(() => SelectedPage = "home");
        SelectSetupCommand = new RelayCommand(() => SelectedPage = "setup");
        SelectUpdatesCommand = new RelayCommand(() => SelectedPage = "updates");
        SelectSettingsCommand = new RelayCommand(() => SelectedPage = "settings");
        SelectModsCommand = new RelayCommand(() => SelectedPage = "mods");
        OpenModsFolderCommand = new RelayCommand(OpenModsFolder);
        RefreshModsCommand = new RelayCommand(() => _ = RefreshModsAsync());
        BrowseModsFolderCommand = new RelayCommand(BrowseModsFolder);
        ResetModsFolderCommand = new RelayCommand(() => ModsFolder = "");

        SelectAlphaSapphireCommand = new RelayCommand(() => SelectedEdition = "alpha_sapphire");
        SelectOmegaRubyCommand = new RelayCommand(() => SelectedEdition = "omega_ruby");

        CycleThemeCommand = new RelayCommand(() =>
        {
            ThemeId = ThemePalette.Next(_themeId);
        });

        BrowseBaseGameCommand = new RelayCommand(BrowseBaseGame);
        BrowseUpdateCiaCommand = new RelayCommand(BrowseUpdateCia);
        PrepareBuildCommand = new RelayCommand(() => _ = PrepareBuildAsync(), () => !IsBusy);
        BrowseDumpFolderCommand = new RelayCommand(BrowseDumpFolder);
        ValidateDumpCommand = new RelayCommand(() => _ = ValidateDumpAsync(), () => !IsBusy);
        PlayCommand = new RelayCommand(() => _ = PlayAsync(), () => !IsBusy);
    }

    public ICommand SelectHomeCommand { get; }
    public ICommand SelectSetupCommand { get; }
    public ICommand SelectUpdatesCommand { get; }
    public ICommand SelectSettingsCommand { get; }
    public ICommand SelectModsCommand { get; }
    public ICommand OpenModsFolderCommand { get; }
    public ICommand RefreshModsCommand { get; }
    public ICommand BrowseModsFolderCommand { get; }
    public ICommand ResetModsFolderCommand { get; }
    public ICommand SelectAlphaSapphireCommand { get; }
    public ICommand SelectOmegaRubyCommand { get; }
    public ICommand CycleThemeCommand { get; }
    public ICommand BrowseBaseGameCommand { get; }
    public ICommand BrowseUpdateCiaCommand { get; }
    public ICommand PrepareBuildCommand { get; }
    public ICommand BrowseDumpFolderCommand { get; }
    public ICommand ValidateDumpCommand { get; }
    public ICommand PlayCommand { get; }

    public ObservableCollection<ReleaseNoteCard> Releases { get; } = [];
    public ObservableCollection<ModItemViewModel> Mods { get; } = [];

    public IReadOnlyList<string> ResolutionScales { get; } = ["1x", "2x", "3x", "4x"];
    public IReadOnlyList<string> ScreenLayouts { get; } = ["large_top", "side_by_side", "stacked", "top_only", "bottom_only"];
    public IReadOnlyList<string> WindowModes { get; } = ["Windowed", "Borderless Fullscreen"];
    public IReadOnlyList<string> PresentationFilters { get; } = ["Linear", "Nearest"];

    public string SelectedPage
    {
        get => _selectedPage;
        set
        {
            if (SetProperty(ref _selectedPage, value))
            {
                RaisePropertyChanged(nameof(IsHomeSelected));
                RaisePropertyChanged(nameof(IsSetupSelected));
                RaisePropertyChanged(nameof(IsUpdatesSelected));
                RaisePropertyChanged(nameof(IsSettingsSelected));
                RaisePropertyChanged(nameof(IsModsSelected));
                if (value == "mods")
                    _ = RefreshModsAsync();
                RaisePropertyChanged(nameof(IsInnerPage));
            }
        }
    }

    public bool IsHomeSelected
    {
        get => _selectedPage == "home";
        set { if (value) SelectedPage = "home"; }
    }
    public bool IsSetupSelected
    {
        get => _selectedPage == "setup";
        set { if (value) SelectedPage = "setup"; }
    }
    public bool IsUpdatesSelected
    {
        get => _selectedPage == "updates";
        set { if (value) SelectedPage = "updates"; }
    }
    public bool IsSettingsSelected
    {
        get => _selectedPage == "settings";
        set { if (value) SelectedPage = "settings"; }
    }
    public bool IsModsSelected
    {
        get => _selectedPage == "mods";
        set { if (value) SelectedPage = "mods"; }
    }
    public bool IsInnerPage => _selectedPage != "home";

    public string SelectedEdition
    {
        get => _selectedEdition;
        set
        {
            if (SetProperty(ref _selectedEdition, value))
            {
                SettingsStore.SelectedEdition = value;
                RaisePropertyChanged(nameof(IsAlphaSapphireSelected));
                RaisePropertyChanged(nameof(IsOmegaRubySelected));
                RaisePropertyChanged(nameof(EditionLabel));
                _ = RefreshModsAsync(); // game-mismatch warnings depend on the edition
            }
        }
    }

    public bool IsAlphaSapphireSelected
    {
        get => _selectedEdition == "alpha_sapphire";
        set { if (value) SelectedEdition = "alpha_sapphire"; }
    }
    public bool IsOmegaRubySelected
    {
        get => _selectedEdition == "omega_ruby";
        set { if (value) SelectedEdition = "omega_ruby"; }
    }
    public string EditionLabel => _selectedEdition == "omega_ruby" ? "Omega Ruby · v1.4 (Planned)" : "Alpha Sapphire · v1.4";

    public string BaseGamePath
    {
        get => _baseGamePath;
        set
        {
            if (SetProperty(ref _baseGamePath, value))
                SettingsStore.BaseGamePath = value;
        }
    }

    public string UpdateFilePath
    {
        get => _updateFilePath;
        set
        {
            if (SetProperty(ref _updateFilePath, value))
                SettingsStore.UpdateFilePath = value;
        }
    }

    public string DumpFolder
    {
        get => _dumpFolder;
        set
        {
            if (SetProperty(ref _dumpFolder, value))
                SettingsStore.DumpFolder = value;
        }
    }

    public string ThemeId
    {
        get => _themeId;
        set
        {
            var norm = ThemePalette.Normalize(value);
            if (SetProperty(ref _themeId, norm))
            {
                SettingsStore.ThemeId = norm;
                ThemePalette.Apply(norm);
                RaisePropertyChanged(nameof(CurrentThemeLabel));
            }
        }
    }
    public string CurrentThemeLabel => ThemePalette.GetOption(_themeId).Name;

    public string ResolutionScale
    {
        get => _resolutionScale;
        set { if (SetProperty(ref _resolutionScale, value)) SettingsStore.ResolutionScale = value; }
    }
    public string ScreenLayout
    {
        get => _screenLayout;
        set { if (SetProperty(ref _screenLayout, value)) SettingsStore.ScreenLayout = value; }
    }
    public string WindowMode
    {
        get => _windowMode;
        set { if (SetProperty(ref _windowMode, value)) SettingsStore.WindowMode = value; }
    }
    public string PresentationFilter
    {
        get => _presentationFilter;
        set { if (SetProperty(ref _presentationFilter, value)) SettingsStore.PresentationFilter = value; }
    }
    public bool ExperimentalWidescreen
    {
        get => _experimentalWidescreen;
        set { if (SetProperty(ref _experimentalWidescreen, value)) SettingsStore.ExperimentalWidescreen = value; }
    }

    public bool IsDumpValid
    {
        get => _isDumpValid;
        private set
        {
            if (SetProperty(ref _isDumpValid, value))
                RaisePropertyChanged(nameof(NeedsSetupAttention));
        }
    }
    public bool NeedsSetupAttention => !IsDumpValid;

    public bool IsBusy
    {
        get => _isBusy;
        private set => SetProperty(ref _isBusy, value);
    }

    public string StatusHeadline
    {
        get => _statusHeadline;
        private set => SetProperty(ref _statusHeadline, value);
    }
    public string StatusDetail
    {
        get => _statusDetail;
        private set => SetProperty(ref _statusDetail, value);
    }
    public string VersionLabel
    {
        get => _versionLabel;
        private set => SetProperty(ref _versionLabel, value);
    }
    public string SetupFeedback
    {
        get => _setupFeedback;
        private set => SetProperty(ref _setupFeedback, value);
    }

    // ------------------------------------------------------------------ mods

    /// <summary>Mods folder as typed in Settings; empty means the default.</summary>
    public string ModsFolder
    {
        get => _modsFolder;
        set
        {
            if (SetProperty(ref _modsFolder, value?.Trim() ?? ""))
            {
                SettingsStore.ModsFolder = _modsFolder;
                RaisePropertyChanged(nameof(EffectiveModsFolder));
                _ = RefreshModsAsync();
            }
        }
    }
    public string EffectiveModsFolder => SettingsStore.EffectiveModsFolder;
    public string ModsSummary
    {
        get => _modsSummary;
        private set => SetProperty(ref _modsSummary, value);
    }
    public string ModsFeedback
    {
        get => _modsFeedback;
        private set
        {
            if (SetProperty(ref _modsFeedback, value))
                RaisePropertyChanged(nameof(HasModsFeedback));
        }
    }
    public bool HasModsFeedback => !string.IsNullOrEmpty(_modsFeedback);
    public bool ModsHaveIssues
    {
        get => _modsHaveIssues;
        private set => SetProperty(ref _modsHaveIssues, value);
    }
    public bool HasNoMods => Mods.Count == 0;

    private object ModPayload(object? extra = null)
    {
        var d = new Dictionary<string, object?>
        {
            ["settings_path"] = SettingsStore.FilePath,
            ["mods_dir"] = SettingsStore.EffectiveModsFolder,
            ["edition"] = _selectedEdition,
        };
        if (!string.IsNullOrWhiteSpace(_dumpFolder))
            d["prepared_dir"] = _dumpFolder;
        if (extra is not null)
            foreach (var p in extra.GetType().GetProperties())
                d[p.Name] = p.GetValue(extra);
        return d;
    }

    private void ApplyModList(JsonElement res)
    {
        SettingsStore.Reload(); // the bridge may have written EnabledMods / ModOrder
        Mods.Clear();
        var issues = false;
        if (res.TryGetProperty("mods", out var arr) && arr.ValueKind == JsonValueKind.Array)
        {
            foreach (var m in arr.EnumerateArray())
            {
                var item = new ModItemViewModel(m, SetModEnabledAsync);
                issues |= item.HasProblems || item.HasConflicts;
                Mods.Add(item);
            }
        }
        ModsHaveIssues = issues;
        RaisePropertyChanged(nameof(HasNoMods));
        var summary = res.TryGetProperty("summary", out var s) ? s.GetString() ?? "" : "";
        if (res.TryGetProperty("originals", out var o) && !(o.TryGetProperty("complete", out var c) && c.GetBoolean()))
            summary += " Prepare your game in Setup to check mods against every original file.";
        ModsSummary = summary;
    }

    public async Task RefreshModsAsync()
    {
        try
        {
            ApplyModList(await _bridge.RequestAsync("list_mods", ModPayload()));
        }
        catch (Exception ex)
        {
            ModsSummary = "Could not read mods.";
            ModsFeedback = ex.Message;
        }
    }

    private async Task SetModEnabledAsync(ModItemViewModel mod, bool enabled)
    {
        try
        {
            ModsFeedback = "";
            ApplyModList(await _bridge.RequestAsync("set_mod_enabled", ModPayload(new { id = mod.Id, enabled })));
        }
        catch (Exception ex)
        {
            ModsFeedback = ex.Message;
            await RefreshModsAsync();
        }
    }

    /// <summary>Move a mod in the load order (drag and drop on the Mods page).</summary>
    public async Task MoveModAsync(ModItemViewModel mod, int newIndex)
    {
        var oldIndex = Mods.IndexOf(mod);
        newIndex = Math.Clamp(newIndex, 0, Mods.Count - 1);
        if (oldIndex < 0 || oldIndex == newIndex) return;
        Mods.Move(oldIndex, newIndex);
        try
        {
            ModsFeedback = "";
            var order = Mods.Select(m => m.Id).ToArray();
            ApplyModList(await _bridge.RequestAsync("set_mod_order", ModPayload(new { order })));
        }
        catch (Exception ex)
        {
            ModsFeedback = ex.Message;
            await RefreshModsAsync();
        }
    }

    /// <summary>Install dropped .zip files into the mods folder (the bridge checks each first).</summary>
    public async Task InstallModsAsync(IEnumerable<string> paths)
    {
        var messages = new List<string>();
        foreach (var path in paths)
        {
            var name = Path.GetFileName(path);
            if (!path.EndsWith(".zip", StringComparison.OrdinalIgnoreCase))
            {
                messages.Add($"{name}: only .zip files can be dropped here.");
                continue;
            }
            try
            {
                var res = await _bridge.RequestAsync("install_mod", ModPayload(new { path }));
                ApplyModList(res);
                messages.Add($"Installed {(res.TryGetProperty("installed", out var id) ? id.GetString() : name)}.");
            }
            catch (Exception ex)
            {
                messages.Add($"{name} was not installed: {ex.Message}");
            }
        }
        ModsFeedback = string.Join("\n", messages);
    }

    private void OpenModsFolder()
    {
        var dir = SettingsStore.EffectiveModsFolder;
        try
        {
            Directory.CreateDirectory(dir);
            Process.Start(new ProcessStartInfo { FileName = dir, UseShellExecute = true });
        }
        catch (Exception ex)
        {
            ModsFeedback = $"Could not open {dir}: {ex.Message}";
        }
    }

    private void BrowseModsFolder()
    {
        var dialog = new OpenFolderDialog { Title = "Select the folder eonRS reads mods from", Multiselect = false };
        if (dialog.ShowDialog() == true)
            ModsFolder = dialog.FolderName;
    }

    public async Task InitializeAsync()
    {
        try
        {
            var rel = await _bridge.RequestAsync("release_info");
            if (rel.TryGetProperty("version", out var v) && v.GetString() is { } ver)
                VersionLabel = $"v{ver}";

            Releases.Clear();
            if (rel.TryGetProperty("releases", out var arr) && arr.ValueKind == JsonValueKind.Array)
            {
                foreach (var item in arr.EnumerateArray())
                {
                    var items = new List<string>();
                    if (item.TryGetProperty("sections", out var secs))
                    {
                        foreach (var sec in secs.EnumerateArray())
                            if (sec.TryGetProperty("items", out var its))
                                foreach (var line in its.EnumerateArray())
                                    if (line.GetString() is { } s) items.Add(s);
                    }
                    Releases.Add(new ReleaseNoteCard(
                        item.GetProperty("version").GetString() ?? "0.1.0",
                        item.GetProperty("date").GetString() ?? "",
                        item.GetProperty("summary").GetString() ?? "",
                        items));
                }
            }

            await RefreshStatusAsync();
            await RefreshModsAsync();
        }
        catch (Exception ex)
        {
            IsDumpValid = false;
            StatusHeadline = "Bridge unavailable";
            StatusDetail = ex.Message;
        }
    }

    public async Task RefreshStatusAsync()
    {
        try
        {
            var st = await _bridge.RequestAsync("status", new { dump_dir = _dumpFolder });
            IsDumpValid = st.TryGetProperty("dump_valid", out var dv) && dv.GetBoolean();
            var summary = st.TryGetProperty("summary", out var sm) ? sm.GetString() ?? "" : "";
            StatusHeadline = IsDumpValid ? "Dump verified · Step 4 ARM lifter ready" : "Dump required";
            StatusDetail = summary;
        }
        catch (Exception ex)
        {
            IsDumpValid = false;
            StatusHeadline = "Status check failed";
            StatusDetail = ex.Message;
        }
    }

    private void BrowseBaseGame()
    {
        var dialog = new OpenFileDialog
        {
            Title = "Select decrypted ORAS Base Game (.3ds, .cci, or .cia)",
            Filter = "3DS Game Containers (*.3ds;*.cci;*.cia)|*.3ds;*.cci;*.cia|All Files (*.*)|*.*",
        };
        if (dialog.ShowDialog() == true)
            BaseGamePath = dialog.FileName;
    }

    private void BrowseUpdateCia()
    {
        var dialog = new OpenFileDialog
        {
            Title = "Select decrypted ORAS v1.4 Update (.cia)",
            Filter = "3DS Update CIA (*.cia)|*.cia|All Files (*.*)|*.*",
        };
        if (dialog.ShowDialog() == true)
            UpdateFilePath = dialog.FileName;
    }

    private async Task PrepareBuildAsync()
    {
        IsBusy = true;
        SetupFeedback = "Parsing NCSD/CIA containers, decompressing code.bin, applying v1.4 overlay, verifying SHA-256, and hashing original files for the mod checker (about half a minute)…";
        try
        {
            var res = await _bridge.RequestAsync("prepare_build", new
            {
                base_path = _baseGamePath,
                update_path = _updateFilePath,
            });
            if (res.TryGetProperty("output_dir", out var outDir) && outDir.GetString() is { } dir)
                DumpFolder = dir;
            SetupFeedback = res.TryGetProperty("summary", out var s) ? s.GetString() ?? "Game prepared." : "Game prepared.";
            await RefreshStatusAsync();
        }
        catch (Exception ex)
        {
            IsDumpValid = false;
            SetupFeedback = ex.Message;
            StatusHeadline = "Setup failed";
            StatusDetail = ex.Message;
        }
        finally
        {
            IsBusy = false;
        }
    }

    private void BrowseDumpFolder()
    {
        var dialog = new OpenFolderDialog
        {
            Title = "Select your dumped ORAS folder (containing exefs/code.bin and romfs/*.cro)",
            Multiselect = false,
        };
        if (dialog.ShowDialog() == true)
        {
            DumpFolder = dialog.FolderName;
            _ = ValidateDumpAsync();
        }
    }

    private async Task ValidateDumpAsync()
    {
        IsBusy = true;
        SetupFeedback = "Validating code.bin & CRO0 modules via eonrs-loader…";
        try
        {
            var res = await _bridge.RequestAsync("validate_dump", new { dump_dir = _dumpFolder });
            SetupFeedback = res.TryGetProperty("summary", out var s) ? s.GetString() ?? "Dump verified." : "Dump verified.";
            await RefreshStatusAsync();
        }
        catch (Exception ex)
        {
            IsDumpValid = false;
            SetupFeedback = $"Validation failed: {ex.Message}";
            StatusHeadline = "Invalid dump folder";
            StatusDetail = ex.Message;
        }
        finally
        {
            IsBusy = false;
        }
    }

    private async Task PlayAsync()
    {
        if (!IsDumpValid)
        {
            SelectedPage = "setup";
            return;
        }
        IsBusy = true;
        try
        {
            await _bridge.RequestAsync("launch", new
            {
                edition = _selectedEdition,
                dump_dir = _dumpFolder,
                scale = _resolutionScale.TrimEnd('x'),
                screen_layout = _screenLayout,
                filter = _presentationFilter.ToLowerInvariant(),
                widescreen = _experimentalWidescreen,
                settings_path = SettingsStore.FilePath,
                mods_dir = SettingsStore.EffectiveModsFolder,
                prepared_dir = _dumpFolder,
            });
        }
        catch (BridgeBackendException ex)
        {
            StatusHeadline = "Runtime not built yet";
            StatusDetail = ex.Message;
        }
        catch (Exception ex)
        {
            StatusHeadline = "Launch failed";
            StatusDetail = ex.Message;
        }
        finally
        {
            IsBusy = false;
        }
    }

    public ValueTask DisposeAsync() => _bridge.DisposeAsync();
}
