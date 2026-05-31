using System.Collections.Specialized;
using Avalonia.Controls;
using Avalonia.Platform.Storage;
using DepotDownloaderUI.ViewModels;

namespace DepotDownloaderUI.Views;

public partial class MainWindow : Window
{
    public MainWindow()
    {
        InitializeComponent();

        DataContextChanged += (_, _) =>
        {
            if (DataContext is MainWindowViewModel vm)
            {
                vm.BrowseRequested += OnBrowseRequested;
                vm.LogLines.CollectionChanged += OnLogChanged;
            }
        };
    }

    private async void OnBrowseRequested(object? sender, System.EventArgs e)
    {
        var folders = await StorageProvider.OpenFolderPickerAsync(new FolderPickerOpenOptions
        {
            Title = "Choose install directory",
            AllowMultiple = false,
        });

        if (folders.Count > 0 && DataContext is MainWindowViewModel vm)
            vm.InstallDir = folders[0].Path.LocalPath;
    }

    private void OnLogChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        // Auto-scroll to bottom when new lines arrive
        var list = this.FindControl<ListBox>("LogList");
        if (list?.ItemCount > 0)
        {
            list.ScrollIntoView(list.ItemCount - 1);
        }
    }
}
