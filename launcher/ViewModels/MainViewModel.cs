using System.Collections.ObjectModel;
using System.Diagnostics;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Windows;
using System.Windows.Input;
using EonRS.Launcher.Properties;
using EonRS.Launcher.Services;
using Microsoft.Win32;

namespace EonRS.Launcher.ViewModels;

public sealed record ReleaseNoteCard(string Version, string Date, string Summary, IReadOnlyList<string> Items);

public sealed class MainViewModel : BindableBase, IAsyncDisposable
{
    private const string NoReplayLabel = "(None — start from boot)";
    private readonly BridgeClient _bridge = new();
    private readonly BootLauncher _boot = new();
    private readonly List<string> _devLogLines = [];
    private IReadOnlyList<string> _devReplays = [NoReplayLabel];
    private string _selectedPage = "home";
    private string _selectedEdition = SettingsStore.SelectedEdition;
    private string _baseGamePath = SettingsStore.BaseGamePath;
    private string _updateFilePath = SettingsStore.UpdateFilePath;
    private string _dumpFolder = SettingsStore.DumpFolder;
    private string _systemFontPath = SettingsStore.SystemFontPath;
    private string _systemFontStatus = "Checking system font…";
    private string _themeId = ThemePalette.Normalize(SettingsStore.ThemeId);
    private string _resolutionScale = SettingsStore.ResolutionScale;
    private string _screenLayout = SettingsStore.ScreenLayout switch
    {
        "side_by_side" => "Side by side",
        "top_only" => "Top only",
        "bottom_only" => "Bottom only",
        _ => "Stacked",
    };
    private string _windowMode = SettingsStore.WindowMode;
    private string _presentationFilter = SettingsStore.PresentationFilter;
    private bool _experimentalWidescreen = SettingsStore.ExperimentalWidescreen;
    private bool _useGpuRenderer = SettingsStore.UseGpuRenderer;
    private bool _muteAudio = SettingsStore.MuteAudio;
    private bool _developerToolsEnabled = SettingsStore.DeveloperToolsEnabled;
    private bool _devRecordSession = SettingsStore.DevRecordSession;
    private bool _devBuildBeforeLaunch = SettingsStore.DevBuildBeforeLaunch;
    private string _devInputScript = SettingsStore.DevInputScript;
    private string _devRenderFromVblank = SettingsStore.DevRenderFromVblank;
    private string _devExtraArgs = SettingsStore.DevExtraArgs;
    private string _devOutputLog = "";
    private bool _isGameRunning;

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

    private readonly ModHubClient _hub = new();
    private HubList? _hubList;
    private bool _isBrowseView;
    private bool _hubBusy;
    private string _hubStatus = "";
    private string _hubSearch = "";
    private string _hubTypeFilter = "All types";
    private string _hubGameFilter = "All games";

    /// <summary>Where the hub list comes from: the published resolved.json, or a local file
    /// given with --hub-list (screenshots, testing).</summary>
    public static string HubListSource { get; set; } = ModHubClient.DefaultListUrl;

    /// <summary>--mods-dir: read mods from this folder for this run only (not saved).</summary>
    public static string? ModsDirOverride { get; set; }

    public MainViewModel()
    {
        ThemePalette.Apply(_themeId);

        SelectHomeCommand = new RelayCommand(() => SelectedPage = "home");
        SelectSetupCommand = new RelayCommand(() => SelectedPage = "setup");
        SelectUpdatesCommand = new RelayCommand(() => SelectedPage = "updates");
        SelectSettingsCommand = new RelayCommand(() => SelectedPage = "settings");
        SelectModsCommand = new RelayCommand(() => SelectedPage = "mods");
        SelectDevCommand = new RelayCommand(() => SelectedPage = "dev");
        OpenModsFolderCommand = new RelayCommand(OpenModsFolder);
        RefreshModsCommand = new RelayCommand(() => _ = IsBrowseView ? RefreshHubAsync() : RefreshModsAsync());
        ShowInstalledModsCommand = new RelayCommand(() => IsBrowseView = false);
        ShowBrowseModsCommand = new RelayCommand(() => IsBrowseView = true);
        BrowseModsFolderCommand = new RelayCommand(BrowseModsFolder);
        ResetModsFolderCommand = new RelayCommand(() => ModsFolder = "");
        BrowseSystemFontCommand = new RelayCommand(BrowseSystemFont);
        InstallSystemFontCommand = new RelayCommand(() => _ = InstallSystemFontAsync(), () => !IsBusy);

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
        CapturePerformanceCommand = new RelayCommand(() => _ = LaunchGameAsync(false, true), () => !IsBusy);
        DevLaunchCommand = new RelayCommand(() => _ = LaunchGameAsync(devMode: true), () => !IsBusy);
        BuildDevCommand = new RelayCommand(() => _ = BuildDevAsync(), () => !IsBusy && HasRepoRoot);
        VerifyReplayCommand = new RelayCommand(() => _ = VerifyReplayAsync(), () => !IsBusy && !string.IsNullOrWhiteSpace(DevInputScript));
        StopGameCommand = new RelayCommand(() => _boot.StopActive(), () => IsGameRunning);
        RefreshReplaysCommand = new RelayCommand(RefreshDevReplays);
        BrowseDevInputScriptCommand = new RelayCommand(BrowseDevInputScript);
        ClearDevInputScriptCommand = new RelayCommand(() => DevInputScript = "");
        ClearDevLogCommand = new RelayCommand(ClearDevLog);
        OpenReplaysFolderCommand = new RelayCommand(() => OpenFolder(Path.Combine(RepositoryLocator.TryFindRoot() ?? AppContext.BaseDirectory, "replays")));
        OpenAutoReplaysFolderCommand = new RelayCommand(() => OpenFolder(Path.Combine(RepositoryLocator.TryFindRoot() ?? AppContext.BaseDirectory, "replays", "auto")));
        OpenBootReportFolderCommand = new RelayCommand(() => OpenFolder(Path.Combine(WorkPaths.WorkDir, "boot-report")));
        RefreshDevReplays();
    }

    public ICommand SelectHomeCommand { get; }
    public ICommand SelectSetupCommand { get; }
    public ICommand SelectUpdatesCommand { get; }
    public ICommand SelectSettingsCommand { get; }
    public ICommand SelectModsCommand { get; }
    public ICommand SelectDevCommand { get; }
    public ICommand OpenModsFolderCommand { get; }
    public ICommand RefreshModsCommand { get; }
    public ICommand ShowInstalledModsCommand { get; }
    public ICommand ShowBrowseModsCommand { get; }
    public ICommand BrowseModsFolderCommand { get; }
    public ICommand ResetModsFolderCommand { get; }
    public ICommand BrowseSystemFontCommand { get; }
    public ICommand InstallSystemFontCommand { get; }
    public ICommand SelectAlphaSapphireCommand { get; }
    public ICommand SelectOmegaRubyCommand { get; }
    public ICommand CycleThemeCommand { get; }
    public ICommand BrowseBaseGameCommand { get; }
    public ICommand BrowseUpdateCiaCommand { get; }
    public ICommand PrepareBuildCommand { get; }
    public ICommand BrowseDumpFolderCommand { get; }
    public ICommand ValidateDumpCommand { get; }
    public ICommand PlayCommand { get; }
    public ICommand CapturePerformanceCommand { get; }
    public ICommand DevLaunchCommand { get; }
    public ICommand BuildDevCommand { get; }
    public ICommand VerifyReplayCommand { get; }
    public ICommand StopGameCommand { get; }
    public ICommand RefreshReplaysCommand { get; }
    public ICommand BrowseDevInputScriptCommand { get; }
    public ICommand ClearDevInputScriptCommand { get; }
    public ICommand ClearDevLogCommand { get; }
    public ICommand OpenReplaysFolderCommand { get; }
    public ICommand OpenAutoReplaysFolderCommand { get; }
    public ICommand OpenBootReportFolderCommand { get; }

    public IReadOnlyList<string> DevReplays
    {
        get => _devReplays;
        private set => SetProperty(ref _devReplays, value);
    }

    public ObservableCollection<ReleaseNoteCard> Releases { get; } = [];
    public ObservableCollection<ModItemViewModel> Mods { get; } = [];
    public ObservableCollection<HubModItemViewModel> HubMods { get; } = [];
    private readonly List<HubModItemViewModel> _hubAll = [];
    public IReadOnlyList<string> HubTypeFilters { get; } = ["All types", "data", "assets", "code"];
    public IReadOnlyList<string> HubGameFilters { get; } = ["All games", "Alpha Sapphire", "Omega Ruby"];

    public IReadOnlyList<string> ResolutionScales { get; } = ["1x", "2x", "3x", "4x"];
    public IReadOnlyList<string> ScreenLayouts { get; } = ["Stacked", "Side by side", "Top only", "Bottom only"];
    public IReadOnlyList<string> WindowModes { get; } = ["Windowed", "Borderless Fullscreen"];
    public IReadOnlyList<string> PresentationFilters { get; } = ["Linear", "Nearest"];

    public bool MuteAudio
    {
        get => _muteAudio;
        set
        {
            if (SetProperty(ref _muteAudio, value))
                SettingsStore.MuteAudio = value;
        }
    }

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
                RaisePropertyChanged(nameof(IsDevSelected));
                if (value == "mods")
                    _ = RefreshModsAsync();
                else if (value == "dev")
                    RefreshDevReplays();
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
    public bool IsDevSelected
    {
        get => _selectedPage == "dev";
        set { if (value) SelectedPage = "dev"; }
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
        set
        {
            if (ScreenLayouts.Contains(value) && SetProperty(ref _screenLayout, value))
                SettingsStore.ScreenLayout = value.ToLowerInvariant().Replace(' ', '_');
        }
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
    public bool UseGpuRenderer
    {
        get => _useGpuRenderer;
        set { if (SetProperty(ref _useGpuRenderer, value)) SettingsStore.UseGpuRenderer = value; }
    }
    public bool DeveloperToolsEnabled
    {
        get => _developerToolsEnabled;
        set
        {
            if (SetProperty(ref _developerToolsEnabled, value))
            {
                SettingsStore.DeveloperToolsEnabled = value;
                if (!value && _selectedPage == "dev")
                    SelectedPage = "settings";
            }
        }
    }
    public bool DevRecordSession
    {
        get => _devRecordSession;
        set
        {
            if (SetProperty(ref _devRecordSession, value))
            {
                SettingsStore.DevRecordSession = value;
                RaisePropertyChanged(nameof(DevLaunchButtonLabel));
            }
        }
    }
    public bool DevBuildBeforeLaunch
    {
        get => _devBuildBeforeLaunch;
        set { if (SetProperty(ref _devBuildBeforeLaunch, value)) SettingsStore.DevBuildBeforeLaunch = value; }
    }
    public string SelectedDevReplay
    {
        get => string.IsNullOrWhiteSpace(_devInputScript) ? NoReplayLabel : _devInputScript;
        set
        {
            if (value is null)
                return;
            var next = string.IsNullOrWhiteSpace(value) || value == NoReplayLabel ? "" : value.Trim();
            DevInputScript = next;
            RaisePropertyChanged();
        }
    }
    public string DevInputScript
    {
        get => _devInputScript;
        set
        {
            if (SetProperty(ref _devInputScript, value?.Trim() ?? ""))
            {
                SettingsStore.DevInputScript = _devInputScript;
                if (!string.IsNullOrEmpty(_devInputScript) && !_devReplays.Contains(_devInputScript))
                    DevReplays = [.. _devReplays, _devInputScript];
                RaisePropertyChanged(nameof(SelectedDevReplay));
                CommandManager.InvalidateRequerySuggested();
            }
        }
    }
    public string DevRenderFromVblank
    {
        get => _devRenderFromVblank;
        set { if (SetProperty(ref _devRenderFromVblank, value?.Trim() ?? "")) SettingsStore.DevRenderFromVblank = _devRenderFromVblank; }
    }
    public string DevExtraArgs
    {
        get => _devExtraArgs;
        set { if (SetProperty(ref _devExtraArgs, value?.Trim() ?? "")) SettingsStore.DevExtraArgs = _devExtraArgs; }
    }
    public string DevOutputLog
    {
        get => _devOutputLog;
        private set => SetProperty(ref _devOutputLog, value);
    }
    public bool IsGameRunning
    {
        get => _isGameRunning;
        private set
        {
            if (SetProperty(ref _isGameRunning, value))
                CommandManager.InvalidateRequerySuggested();
        }
    }
    public string DevLaunchButtonLabel => _devRecordSession ? "Dev Launch (REC)" : "Dev Launch";
    public bool HasRepoRoot => RepositoryLocator.TryFindRoot() is not null;
    public string DevRepoNote => HasRepoRoot
        ? "Repository detected — eonrs-boot can be built automatically with --features dev."
        : "No Cargo repository detected — using prebuilt eonrs-boot.exe next to the launcher.";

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
        private set
        {
            if (SetProperty(ref _isBusy, value))
            {
                ((RelayCommand)CapturePerformanceCommand).RaiseCanExecuteChanged();
                CommandManager.InvalidateRequerySuggested();
            }
        }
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

    // ------------------------------------------------------------------ system font

    /// <summary>Path of the player's own system font file (Settings).</summary>
    public string SystemFontPath
    {
        get => _systemFontPath;
        set
        {
            if (SetProperty(ref _systemFontPath, value?.Trim() ?? ""))
                SettingsStore.SystemFontPath = _systemFontPath;
        }
    }
    public string SystemFontStatus
    {
        get => _systemFontStatus;
        private set => SetProperty(ref _systemFontStatus, value);
    }

    private void BrowseSystemFont()
    {
        var dialog = new OpenFileDialog
        {
            Title = "Select the system font dumped from your 3DS (cbf_std.bcfnt.lz or shared_font.bin)",
            Filter = "3DS system font (*.lz;*.bcfnt;*.bin)|*.lz;*.bcfnt;*.bin|All Files (*.*)|*.*",
        };
        if (dialog.ShowDialog() == true)
        {
            SystemFontPath = dialog.FileName;
            _ = InstallSystemFontAsync();
        }
    }

    /// <summary>Have the bridge verify the font and copy the shared font block into the user
    /// data folder.</summary>
    private async Task InstallSystemFontAsync()
    {
        if (string.IsNullOrWhiteSpace(_systemFontPath))
        {
            SystemFontStatus = "Choose your system font file first.";
            return;
        }
        try
        {
            var res = await _bridge.RequestAsync("set_system_font", new { font_path = _systemFontPath, output_dir = SettingsStore.EffectiveDataFolder });
            SystemFontStatus = res.TryGetProperty("summary", out var s) ? s.GetString() ?? "System font installed." : "System font installed.";
        }
        catch (Exception ex)
        {
            SystemFontStatus = ex.Message;
        }
    }

    private async Task RefreshSystemFontStatusAsync()
    {
        try
        {
            var res = await _bridge.RequestAsync("system_font_status", new { output_dir = SettingsStore.EffectiveDataFolder });
            SystemFontStatus = res.TryGetProperty("summary", out var s) ? s.GetString() ?? "" : "";
        }
        catch (Exception ex)
        {
            SystemFontStatus = ex.Message;
        }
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
    public string EffectiveModsFolder => ModsDirOverride ?? SettingsStore.EffectiveModsFolder;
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
            ["mods_dir"] = ModsDirOverride ?? SettingsStore.EffectiveModsFolder,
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
        MarkInstalledHubMods();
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

    // ------------------------------------------------------------------ mod hub (Browse)

    public bool IsBrowseView
    {
        get => _isBrowseView;
        set
        {
            if (!SetProperty(ref _isBrowseView, value)) return;
            RaisePropertyChanged(nameof(IsInstalledView));
            // The list is fetched only when the player opens Browse (or presses Refresh).
            if (value && _hubList is null && !_hubBusy)
                _ = RefreshHubAsync();
        }
    }
    public bool IsInstalledView => !_isBrowseView;

    public bool HubBusy
    {
        get => _hubBusy;
        private set => SetProperty(ref _hubBusy, value);
    }
    public string HubStatus
    {
        get => _hubStatus;
        private set => SetProperty(ref _hubStatus, value);
    }
    public string HubSearch
    {
        get => _hubSearch;
        set { if (SetProperty(ref _hubSearch, value ?? "")) ApplyHubFilter(); }
    }
    public string HubTypeFilter
    {
        get => _hubTypeFilter;
        set { if (SetProperty(ref _hubTypeFilter, value ?? "All types")) ApplyHubFilter(); }
    }
    public string HubGameFilter
    {
        get => _hubGameFilter;
        set { if (SetProperty(ref _hubGameFilter, value ?? "All games")) ApplyHubFilter(); }
    }
    public bool HasNoHubMods => HubMods.Count == 0;
    public string HubEmptyText => _hubList is null ? "" : _hubAll.Count == 0
        ? "The hub lists no mods yet."
        : "No mods match the search and filters.";

    public async Task RefreshHubAsync()
    {
        if (HubBusy) return;
        HubBusy = true;
        HubStatus = "Loading the community mod list…";
        try
        {
            _hubList = await _hub.FetchListAsync(HubListSource);
            _hubAll.Clear();
            foreach (var m in _hubList.Mods)
                _hubAll.Add(new HubModItemViewModel(m, _hubList.WarningTexts, InstallHubModAsync));
            // installable first, then by name
            _hubAll.Sort((a, b) => a.IsAvailable != b.IsAvailable ? (a.IsAvailable ? -1 : 1)
                : string.Compare(a.Name, b.Name, StringComparison.CurrentCultureIgnoreCase));
            MarkInstalledHubMods();
            ApplyHubFilter();
            var ok = _hubAll.Count(m => m.IsAvailable);
            var updated = _hubList.Updated is { } u ? $" · list updated {u.ToLocalTime():d MMM yyyy, HH:mm}" : "";
            HubStatus = $"{ok} mod{(ok == 1 ? "" : "s")} available{updated}";
        }
        catch (Exception ex)
        {
            HubStatus = $"Could not load the community mod list: {ex.Message}";
        }
        finally
        {
            HubBusy = false;
            RaisePropertyChanged(nameof(HubEmptyText));
        }
    }

    private void MarkInstalledHubMods()
    {
        var installed = Mods
            .GroupBy(m => m.Id).ToDictionary(g => g.Key, g => g.First().Version);
        foreach (var h in _hubAll)
            h.SetInstalled(installed.TryGetValue(h.Id, out var v), v ?? "");
    }

    private void ApplyHubFilter()
    {
        var q = _hubSearch.Trim();
        var game = _hubGameFilter switch { "Alpha Sapphire" => "as", "Omega Ruby" => "or", _ => "" };
        HubMods.Clear();
        foreach (var h in _hubAll)
        {
            if (q.Length > 0 && !h.SearchText.Contains(q, StringComparison.CurrentCultureIgnoreCase)) continue;
            if (_hubTypeFilter != "All types" && !h.Mod.Types.Contains(_hubTypeFilter)) continue;
            if (game.Length > 0 && h.Mod.Game != game && h.Mod.Game != "both") continue;
            HubMods.Add(h);
        }
        RaisePropertyChanged(nameof(HasNoHubMods));
        RaisePropertyChanged(nameof(HubEmptyText));
    }

    private static string ConfirmText(HubModItemViewModel h)
    {
        var m = h.Mod;
        var lines = new List<string>
        {
            h.HasUpdate
                ? $"Update {h.Name} from v{h.InstalledVersion} to v{m.Version}?"
                : $"Install {h.Name} v{m.Version} by {m.Author}?",
            "",
            "Community mods are not reviewed by anyone. Install only mods whose author you trust.",
        };
        if (h.HasWarnings)
        {
            lines.Add("");
            lines.Add("Warnings:");
            lines.AddRange(h.WarningLines.Select(w => $"  •  {w}"));
        }
        lines.Add("");
        lines.Add($"Source: {m.Url}");
        lines.Add($"Download: {HubModItemViewModel.SizeLabel(m.Size)} from {(Uri.TryCreate(m.Download, UriKind.Absolute, out var u) ? u.Host : m.Download)}");
        lines.Add("The download is checked against the SHA-256 in the hub list, then by the same checks as a dropped .zip.");
        return string.Join("\n", lines);
    }

    private async Task InstallHubModAsync(HubModItemViewModel h)
    {
        if (!h.CanInstall) return;
        var answer = MessageBox.Show(ConfirmText(h), h.HasUpdate ? "Update mod" : "Install community mod",
            MessageBoxButton.YesNo, h.HasWarnings ? MessageBoxImage.Warning : MessageBoxImage.Question, MessageBoxResult.No);
        if (answer != MessageBoxResult.Yes) return;

        h.IsInstalling = true;
        var dir = Path.Combine(Path.GetTempPath(), "eonRS-hub", Guid.NewGuid().ToString("N"));
        try
        {
            Directory.CreateDirectory(dir);
            var file = Path.Combine(dir, $"{h.Id}.zip");
            ModsFeedback = $"Downloading {h.Name}…";
            await _hub.DownloadVerifiedAsync(h.Mod.Download, h.Mod.Sha256, file);
            var res = await _bridge.RequestAsync("install_mod", ModPayload(new
            {
                path = file,
                sha256 = h.Mod.Sha256,
                replace = h.HasUpdate,
            }));
            ApplyModList(res);
            ModsFeedback = $"Installed {h.Name} v{h.Version}. Turn it on under Installed.";
        }
        catch (Exception ex)
        {
            ModsFeedback = $"{h.Name} was not installed: {ex.Message}";
        }
        finally
        {
            h.IsInstalling = false;
            try { Directory.Delete(dir, recursive: true); } catch { }
        }
    }

    private void OpenModsFolder()
    {
        var dir = EffectiveModsFolder;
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

            TryAutoDetectDumpFolder();
            await RefreshStatusAsync();
            await RefreshSystemFontStatusAsync();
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
            StatusHeadline = IsDumpValid ? "Ready to play" : "Dump required";
            StatusDetail = summary;
            if (IsDumpValid && RepositoryLocator.FindBootExecutable(RepositoryLocator.TryFindRoot()) is null)
            {
                StatusHeadline = "Native build required";
                StatusDetail = BootLauncher.MissingBootMessage;
            }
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
        SetupFeedback = "Parsing NCSD/CIA containers, decompressing code.bin, applying v1.4 overlay, verifying SHA-256, extracting the full RomFS (about 1.9 GB) and hashing original files for the mod checker (a few minutes)…";
        try
        {
            var res = await _bridge.RequestAsync("prepare_build", new
            {
                base_path = _baseGamePath,
                update_path = _updateFilePath,
                system_font_path = _systemFontPath,
                output_dir = SettingsStore.EffectiveDataFolder,
            });
            if (res.TryGetProperty("output_dir", out var outDir) && outDir.GetString() is { } dir)
                DumpFolder = dir;
            SetupFeedback = res.TryGetProperty("summary", out var s) ? s.GetString() ?? "Game prepared." : "Game prepared.";
            await RefreshStatusAsync();
            await RefreshSystemFontStatusAsync();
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

    private void TryAutoDetectDumpFolder()
    {
        if (!string.IsNullOrWhiteSpace(_dumpFolder))
            return;
        var candidate = Path.Combine(SettingsStore.EffectiveDataFolder, "as-v1.4");
        if (File.Exists(Path.Combine(candidate, "exefs", "code.bin")) || File.Exists(Path.Combine(candidate, "code.bin")))
            DumpFolder = candidate;
    }

    private void RefreshDevReplays()
    {
        var list = new List<string> { NoReplayLabel };
        list.AddRange(BootLauncher.DiscoverReplays(RepositoryLocator.TryFindRoot()));
        if (!string.IsNullOrWhiteSpace(_devInputScript) && !list.Contains(_devInputScript))
            list.Add(_devInputScript);
        DevReplays = list;
        RaisePropertyChanged(nameof(SelectedDevReplay));
    }

    private void BrowseDevInputScript()
    {
        var root = RepositoryLocator.TryFindRoot();
        var replaysDir = root is not null ? Path.Combine(root, "replays") : null;
        var dialog = new OpenFileDialog
        {
            Title = "Select a replay / input script (.txt)",
            Filter = "Replay scripts (*.txt)|*.txt|All Files (*.*)|*.*",
            InitialDirectory = replaysDir is not null && Directory.Exists(replaysDir) ? replaysDir : "",
        };
        if (dialog.ShowDialog() == true)
        {
            var path = dialog.FileName;
            if (root is not null && path.StartsWith(root + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
                path = Path.GetRelativePath(root, path);
            DevInputScript = path;
        }
    }

    private void AppendDevLog(string line)
    {
        void Apply()
        {
            _devLogLines.Add(line);
            if (_devLogLines.Count > 400)
                _devLogLines.RemoveRange(0, _devLogLines.Count - 400);
            DevOutputLog = string.Join(Environment.NewLine, _devLogLines);
        }
        var disp = Application.Current?.Dispatcher;
        if (disp is null || disp.CheckAccess())
            Apply();
        else
            disp.BeginInvoke(Apply);
    }

    private void ClearDevLog()
    {
        _devLogLines.Clear();
        DevOutputLog = "";
    }

    private void OpenFolder(string dir)
    {
        try
        {
            Directory.CreateDirectory(dir);
            Process.Start(new ProcessStartInfo { FileName = dir, UseShellExecute = true });
        }
        catch (Exception ex)
        {
            StatusHeadline = "Could not open folder";
            StatusDetail = ex.Message;
        }
    }

    private static StreamWriter OpenPerformanceCapture(out string path)
    {
        var directory = Directory.CreateDirectory(Path.Combine(WorkPaths.WorkDir, "performance"));
        path = Path.Combine(directory.FullName, $"capture-{Guid.NewGuid():N}.txt");
        return new StreamWriter(new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.Read));
    }

    private Task PlayAsync() => LaunchGameAsync(devMode: false);

    private async Task LaunchGameAsync(bool devMode, bool capturePerformance = false)
    {
        if (!IsDumpValid)
        {
            SelectedPage = "setup";
            return;
        }

        ulong? renderFrom = null;
        if (devMode && !string.IsNullOrWhiteSpace(_devRenderFromVblank))
        {
            if (!ulong.TryParse(_devRenderFromVblank, out var parsed))
            {
                StatusHeadline = "Invalid VBlank";
                StatusDetail = $"Render from VBlank must be a non-negative integer (got '{_devRenderFromVblank}').";
                return;
            }
            renderFrom = parsed;
        }

        IsBusy = true;
        IsGameRunning = true;
        DirectoryInfo? staging = null;
        try
        {
            string? overlay = null;
            string[]? orderedMods = [];
            if (SettingsStore.EnabledMods.Count > 0)
            {
                StatusHeadline = "Preparing enabled mods…";
                Directory.CreateDirectory(WorkPaths.WorkDir);
                staging = Directory.CreateDirectory(Path.Combine(WorkPaths.WorkDir, $"launch-mods-{Guid.NewGuid():N}"));
                var prepared = await _bridge.RequestAsync("build_launch_overlay", ModPayload(new { scratch_dir = staging.FullName }));
                overlay = prepared.GetProperty("romfs_overlay").GetString();
                orderedMods = prepared.TryGetProperty("ordered_mods", out var modOrder)
                    ? modOrder.Deserialize<string[]>() : null;
            }
            var opts = new BootLaunchOptions(
                DumpDir: _dumpFolder,
                UseGpu: _useGpuRenderer,
                MuteAudio: _muteAudio,
                WindowScale: _resolutionScale switch { "1x" => 1, "3x" => 3, "4x" => 4, _ => 2 },
                ScreenLayout: _screenLayout.ToLowerInvariant().Replace(' ', '_'),
                Fullscreen: _windowMode == "Borderless Fullscreen",
                DevMode: devMode,
                DevRecord: devMode && _devRecordSession,
                BuildBeforeLaunch: devMode && _devBuildBeforeLaunch,
                InputScript: devMode ? _devInputScript : null,
                RenderFromVblank: renderFrom,
                RomFsOverlay: overlay,
                ExtraArgs: capturePerformance ? "--profile-frames 60" : devMode ? _devExtraArgs : null);

            string? capturePath = null;
            using var capture = capturePerformance ? OpenPerformanceCapture(out capturePath) : null;
            var capturedLines = 0;

            var res = await _boot.LaunchAsync(
                opts,
                line =>
                {
                    if (capture is not null && (line.StartsWith("perf-present ", StringComparison.Ordinal)
                        || line.StartsWith("profile VBlank ", StringComparison.Ordinal)))
                    {
                        lock (capture)
                        {
                            if (capturedLines < 40_000)
                                capture.WriteLine(line);
                            else if (capturedLines == 40_000)
                                capture.WriteLine("capture limit reached");
                            capturedLines++;
                        }
                        return;
                    }
                    AppendDevLog(line);
                },
                phase =>
                {
                    Application.Current?.Dispatcher.BeginInvoke(() =>
                    {
                        StatusHeadline = phase;
                        StatusDetail = opts.DevRecord
                            ? "Press F5 in-game to mark a checkpoint. Close the window to save the replay."
                            : opts.UseGpu ? "GPU renderer (--gpu)" : "Software renderer";
                    });
                },
                onBuildFingerprint: capture is null ? null : fingerprint =>
                {
                    var profile = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(SettingsStore.PlayerSavePath))).ToLowerInvariant();
                    var order = orderedMods is null ? "unknown" : Convert.ToHexString(JsonSerializer.SerializeToUtf8Bytes(orderedMods));
                    capture.WriteLine($"eonrs-perf v2 boot_sha256={fingerprint} profile_sha256={profile} title={_selectedEdition.Replace(' ', '_')} gpu={opts.UseGpu} mute={opts.MuteAudio} scale={opts.WindowScale} layout={opts.ScreenLayout} fullscreen={opts.Fullscreen} mods={SettingsStore.EnabledMods.Count} ordered_mods_hex={order}");
                });

            capture?.WriteLine($"capture-end exit={res.ExitCode}");
            if (capture is not null && capturePath is not null)
            {
                capture.Dispose();
                await IngestPerformanceCaptureAsync(capturePath);
            }

            if (devMode && _devRecordSession)
                RefreshDevReplays();

            if (res.ExitCode == 0)
            {
                StatusHeadline = res.SavedReplayLine is not null ? "Session saved" : "Ready to play";
                StatusDetail = capturePath is not null ? $"Performance capture saved to {capturePath}"
                    : res.SavedReplayLine ?? "eonrs-boot exited cleanly.";
            }
            else
            {
                StatusHeadline = $"eonrs-boot exited ({res.ExitCode})";
                StatusDetail = res.ErrorSummary ?? "See the Dev Tools output log for details.";
            }
        }
        catch (Exception ex)
        {
            StatusHeadline = "Launch failed";
            StatusDetail = ex.Message;
            AppendDevLog($"error: {ex.Message}");
        }
        finally
        {
            if (staging is not null)
            {
                try { staging.Delete(recursive: true); }
                catch (IOException ex) { AppendDevLog($"Could not remove mod staging: {ex.Message}"); }
                catch (UnauthorizedAccessException ex) { AppendDevLog($"Could not remove mod staging: {ex.Message}"); }
            }
            IsGameRunning = false;
            IsBusy = false;
        }
    }

    /// <summary>The session intake script: <c>EONRS_CAPTURE_INTAKE_SCRIPT</c>, else the copy a
    /// local-player package installs beside the Launcher (<c>learn\</c>), else the repository's.</summary>
    private static string? FindCaptureIntakeScript()
    {
        var env = Environment.GetEnvironmentVariable("EONRS_CAPTURE_INTAKE_SCRIPT");
        if (!string.IsNullOrWhiteSpace(env))
            return env.Trim();
        var packaged = Path.Combine(AppContext.BaseDirectory, "learn", "export_obsidian_notes.py");
        if (File.Exists(packaged))
            return packaged;
        var root = RepositoryLocator.TryFindRoot();
        var repo = root is null ? null : Path.Combine(root, "scripts", "export_obsidian_notes.py");
        return repo is not null && File.Exists(repo) ? repo : null;
    }

    private async Task IngestPerformanceCaptureAsync(string capturePath)
    {
        var script = FindCaptureIntakeScript();
        if (script is null)
            return;

        try
        {
            var start = new ProcessStartInfo("python")
            {
                UseShellExecute = false,
                CreateNoWindow = true,
            };
            start.ArgumentList.Add(script);
            start.ArgumentList.Add("ingest-capture");
            start.ArgumentList.Add(capturePath);
            start.ArgumentList.Add(Path.Combine(WorkPaths.WorkDir, "native-registry.sqlite3"));
            using var process = Process.Start(start);
            if (process is null)
                throw new InvalidOperationException("Could not start Python.");
            await process.WaitForExitAsync();
            if (process.ExitCode != 0)
                AppendDevLog($"Performance capture intake exited ({process.ExitCode}).");
        }
        catch (Exception ex)
        {
            AppendDevLog($"Performance capture intake failed: {ex.Message}");
        }
    }

    private async Task BuildDevAsync()
    {
        IsBusy = true;
        IsGameRunning = true;
        StatusHeadline = "Building eonrs-boot (dev)…";
        StatusDetail = "Running cargo build --release -p eonrs-boot --features dev";
        try
        {
            var code = await _boot.BuildAsync(devFeatures: true, AppendDevLog);
            if (code == 0)
            {
                StatusHeadline = "Build succeeded";
                StatusDetail = "eonrs-boot (dev) is ready to launch.";
            }
            else
            {
                StatusHeadline = $"Build failed ({code})";
                StatusDetail = "Check the Dev Tools output log for compiler errors.";
            }
        }
        catch (Exception ex)
        {
            StatusHeadline = "Build failed";
            StatusDetail = ex.Message;
            AppendDevLog($"error: {ex.Message}");
        }
        finally
        {
            IsGameRunning = false;
            IsBusy = false;
        }
    }

    private async Task VerifyReplayAsync()
    {
        if (string.IsNullOrWhiteSpace(_devInputScript))
            return;
        IsBusy = true;
        IsGameRunning = true;
        try
        {
            var res = await _boot.VerifyCheckpointsAsync(
                _devInputScript,
                _dumpFolder,
                _useGpuRenderer,
                _devBuildBeforeLaunch,
                AppendDevLog,
                phase => Application.Current?.Dispatcher.BeginInvoke(() =>
                {
                    StatusHeadline = phase;
                    StatusDetail = _devInputScript;
                }));
            StatusHeadline = res.ExitCode == 0 ? "Checkpoints verified" : $"Verification failed ({res.ExitCode})";
            StatusDetail = res.ErrorSummary ?? _devInputScript;
        }
        catch (Exception ex)
        {
            StatusHeadline = "Verification failed";
            StatusDetail = ex.Message;
            AppendDevLog($"error: {ex.Message}");
        }
        finally
        {
            IsGameRunning = false;
            IsBusy = false;
        }
    }

    public ValueTask DisposeAsync()
    {
        _boot.Dispose();
        _hub.Dispose();
        return _bridge.DisposeAsync();
    }
}
