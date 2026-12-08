using System.Windows;
using System.Windows.Controls;

namespace EonRS.Launcher.Views;

public partial class SoaringBackdrop : UserControl
{
    public static readonly DependencyProperty IsDimmedProperty =
        DependencyProperty.Register(
            nameof(IsDimmed),
            typeof(bool),
            typeof(SoaringBackdrop),
            new PropertyMetadata(false));

    public SoaringBackdrop()
    {
        InitializeComponent();
    }

    public bool IsDimmed
    {
        get => (bool)GetValue(IsDimmedProperty);
        set => SetValue(IsDimmedProperty, value);
    }
}
