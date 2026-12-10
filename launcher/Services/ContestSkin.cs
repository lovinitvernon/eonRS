using System.Windows;

namespace EonRS.Launcher.Services;

/// <summary>Contest skin: tiled pixel-art surfaces layered over the Eon theme. It replaces
/// only the surface brushes (window, rail, bottom bar, cards); every style and text colour
/// still comes from EonTheme.xaml and the active <see cref="ThemePalette"/>.</summary>
public static class ContestSkin
{
    private static ResourceDictionary? _dict;

    private static ResourceDictionary Dict => _dict ??= new ResourceDictionary
    {
        Source = new Uri("pack://application:,,,/Themes/ContestTheme.xaml", UriKind.Absolute),
    };

    /// <summary>Call after <see cref="ThemePalette.Apply"/>, which resets the same keys.</summary>
    public static void Apply(string edition)
    {
        var resources = Application.Current?.Resources;
        if (resources is null)
            return;

        resources["Launcher.Window"] = Dict[edition == "omega_ruby"
            ? "MainWallpaperRubyBrush"
            : "MainWallpaperSapphireBrush"];
        resources["Launcher.Rail"] = Dict["SidebarBackgroundBrush"];
        resources["Launcher.BottomBar"] = Dict["BottomBarBackgroundBrush"];
        resources["Launcher.CardGlass"] = Dict["ContestCardBrush"];
        resources["Launcher.CardGlassHover"] = Dict["ContestCardActiveBrush"];
    }
}
