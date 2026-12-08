using System.ComponentModel;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using EonRS.Launcher.ViewModels;

namespace EonRS.Launcher;

public partial class MainWindow : Window
{
    private MainViewModel ViewModel => (MainViewModel)DataContext;

    public MainWindow()
    {
        InitializeComponent();
    }

    private async void OnLoaded(object sender, RoutedEventArgs e)
    {
        var startArgs = Environment.GetCommandLineArgs();
        for (int i = 0; i < startArgs.Length - 1; i++)
            if (startArgs[i] == "--mods-dir")
                MainViewModel.ModsDirOverride = startArgs[i + 1]; // this run only, not saved
        await ViewModel.InitializeAsync();

        var args = Environment.GetCommandLineArgs();
        string? hubList = null;
        for (int i = 0; i < args.Length - 1; i++)
            if (args[i] == "--hub-list")
                hubList = args[i + 1];
        for (int i = 0; i < args.Length - 1; i++)
        {
            if (args[i] == "--page")
            {
                ViewModel.SelectedPage = args[i + 1];
                if (args[i + 1] == "mods")
                    await ViewModel.RefreshModsAsync();
            }
        }
        if (hubList is not null)
        {
            // --hub-list <file or https url>: read the hub list from there and open Browse.
            MainViewModel.HubListSource = hubList;
            await ViewModel.RefreshHubAsync();
            ViewModel.IsBrowseView = true;
        }
        for (int i = 0; i < args.Length - 1; i++)
        {
            if (args[i] == "--screenshot")
            {
                var outPath = args[i + 1];
                await Dispatcher.InvokeAsync(() => CaptureToPng(outPath), DispatcherPriority.ApplicationIdle);
                Close();
                return;
            }
        }
    }

    private void CaptureToPng(string outPath)
    {
        UpdateLayout();
        var dpi = VisualTreeHelper.GetDpi(this);
        var width = Math.Max(1, (int)Math.Round(ActualWidth * dpi.DpiScaleX));
        var height = Math.Max(1, (int)Math.Round(ActualHeight * dpi.DpiScaleY));
        var rtb = new RenderTargetBitmap(width, height, dpi.PixelsPerInchX, dpi.PixelsPerInchY, PixelFormats.Pbgra32);
        rtb.Render(WindowFrameBorder);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(rtb));
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(outPath))!);
        using var fs = File.Create(outPath);
        encoder.Save(fs);
    }

    private async void OnClosing(object? sender, CancelEventArgs e)
    {
        await ViewModel.DisposeAsync();
    }

    private void OnWindowStateChanged(object? sender, EventArgs e)
    {
        MaxRestoreIcon.Data = WindowState == WindowState.Maximized
            ? Geometry.Parse("M 0.5,2.5 L 7.5,2.5 L 7.5,9.5 L 0.5,9.5 Z M 2.5,2.5 L 2.5,0.5 L 9.5,0.5 L 9.5,7.5 L 7.5,7.5")
            : Geometry.Parse("M 0.5,0.5 L 9.5,0.5 L 9.5,9.5 L 0.5,9.5 Z");
    }

    private void OnMinimizeClick(object sender, RoutedEventArgs e) => WindowState = WindowState.Minimized;

    private void OnMaximizeRestoreClick(object sender, RoutedEventArgs e) =>
        WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;

    private void OnCloseClick(object sender, RoutedEventArgs e) => Close();

    // ------------------------------------------------------------ Mods page drag and drop
    private const string ModDragFormat = "eonRS.ModItem";
    private Point _dragStart;
    private ModItemViewModel? _dragItem;

    private static T? FindAncestor<T>(DependencyObject? d) where T : DependencyObject
    {
        while (d is not null and not T)
            d = d is Visual or System.Windows.Media.Media3D.Visual3D ? VisualTreeHelper.GetParent(d) : LogicalTreeHelper.GetParent(d);
        return d as T;
    }

    private static bool IsOnDragHandle(DependencyObject? d)
    {
        while (d is not null and not ListBoxItem)
        {
            if (d is FrameworkElement { Tag: "drag-handle" })
                return true;
            d = d is Visual ? VisualTreeHelper.GetParent(d) : LogicalTreeHelper.GetParent(d);
        }
        return false;
    }

    private void OnModsListMouseDown(object sender, MouseButtonEventArgs e)
    {
        _dragItem = null;
        if (!IsOnDragHandle(e.OriginalSource as DependencyObject))
            return;
        _dragStart = e.GetPosition(ModsList);
        _dragItem = FindAncestor<ListBoxItem>(e.OriginalSource as DependencyObject)?.DataContext as ModItemViewModel;
    }

    private void OnModsListMouseMove(object sender, MouseEventArgs e)
    {
        if (_dragItem is null || e.LeftButton != MouseButtonState.Pressed)
            return;
        var delta = e.GetPosition(ModsList) - _dragStart;
        if (Math.Abs(delta.Y) < SystemParameters.MinimumVerticalDragDistance &&
            Math.Abs(delta.X) < SystemParameters.MinimumHorizontalDragDistance)
            return;
        var item = _dragItem;
        _dragItem = null;
        DragDrop.DoDragDrop(ModsList, new DataObject(ModDragFormat, item), DragDropEffects.Move);
    }

    private void OnModsDragOver(object sender, DragEventArgs e)
    {
        e.Effects = e.Data.GetDataPresent(ModDragFormat) ? DragDropEffects.Move
            : e.Data.GetDataPresent(DataFormats.FileDrop) ? DragDropEffects.Copy
            : DragDropEffects.None;
        e.Handled = true;
    }

    private async void OnModsDrop(object sender, DragEventArgs e)
    {
        e.Handled = true;
        if (e.Data.GetData(ModDragFormat) is ModItemViewModel dragged)
        {
            var target = FindAncestor<ListBoxItem>(e.OriginalSource as DependencyObject);
            int index;
            if (target?.DataContext is ModItemViewModel over)
            {
                index = ViewModel.Mods.IndexOf(over);
                // dropping on the lower half of a row puts the mod after it
                if (e.GetPosition(target).Y > target.ActualHeight / 2 && ViewModel.Mods.IndexOf(dragged) > index)
                    index++;
                else if (e.GetPosition(target).Y <= target.ActualHeight / 2 && ViewModel.Mods.IndexOf(dragged) < index)
                    index--;
            }
            else
            {
                index = ViewModel.Mods.Count - 1;
            }
            await ViewModel.MoveModAsync(dragged, index);
        }
        else if (e.Data.GetData(DataFormats.FileDrop) is string[] files)
        {
            await ViewModel.InstallModsAsync(files);
        }
    }
}
