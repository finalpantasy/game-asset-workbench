using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;

namespace Gaw.Workbench;

internal sealed class AudioProject
{
    private readonly CancellationTokenSource stop = new();

    public AudioProject(string folder)
    {
        Folder = folder;
        Server = StudioServer.Start(folder, stop.Token);
    }

    public string Folder { get; }
    public Task<StudioServer> Server { get; }
    public int Owners { get; set; }

    public void Close()
    {
        stop.Cancel();
        try
        {
            Server.WaitAsync(TimeSpan.FromSeconds(6)).GetAwaiter().GetResult().Dispose();
        }
        catch (Exception) when (Server.IsFaulted || stop.IsCancellationRequested) { }
        stop.Dispose();
    }
}

internal sealed class AudioWorkspace : UserControl, IWorkspace
{
    private readonly WebView2 page = new() { Dock = DockStyle.Fill, Visible = false };
    private readonly Label loading = new() { Text = "Opening audio project…", Dock = DockStyle.Fill,
        TextAlign = ContentAlignment.MiddleCenter, ForeColor = Color.Gainsboro, BackColor = Color.FromArgb(17, 21, 29) };
    private readonly WorkbenchApp app;
    private readonly string folder;
    private readonly Uri? initialPage;
    private readonly string? song;
    private AudioProject? project;
    private Uri? address;

    public AudioWorkspace(WorkbenchApp app, string folder, Uri? initialPage = null, string? song = null)
    {
        this.app = app;
        this.folder = folder;
        this.initialPage = initialPage;
        this.song = song;
        Controls.Add(page);
        Controls.Add(loading);
    }

    public async Task Open()
    {
        try
        {
            project = app.OpenAudio(folder);
            StudioServer server = await project.Server;
            if (IsDisposed)
                return;
            Directory.CreateDirectory(Program.Settings);
            var environment = await CoreWebView2Environment.CreateAsync(
                userDataFolder: Path.Combine(Program.Settings, "WebView"));
            if (IsDisposed)
                return;
            await page.EnsureCoreWebView2Async(environment);
            if (IsDisposed)
                return;
            var web = page.CoreWebView2 ?? throw new InvalidOperationException("Could not initialize the Studio window.");
            address = server.Address;
            web.Settings.AreDefaultContextMenusEnabled = false;
            web.NavigationStarting += (_, e) => e.Cancel = !IsProjectPage(e.Uri);
            web.NewWindowRequested += (_, e) =>
            {
                e.Handled = true;
                if (IsProjectPage(e.Uri) && FindForm() is WorkbenchWindow window)
                    _ = window.OpenAudioView(folder, new Uri(e.Uri));
            };
            web.DocumentTitleChanged += (_, _) =>
            {
                if (Parent is WorkspaceTab tab && web.DocumentTitle.Length > 0)
                {
                    string title = web.DocumentTitle.Replace(" · Orchestral Audio Studio", "");
                    tab.Text = title == "GAW Orchestral Audio Studio" ? tab.Request.Title : title;
                    if (FindForm() is WorkbenchWindow window)
                        window.UpdateLayout();
                }
            };
            if (initialPage is null)
                Program.RememberAudioProject(folder);
            page.Source = initialPage ?? (song is null
                ? address
                : new UriBuilder(address) { Query = "session=" + Uri.EscapeDataString(song) }.Uri);
            page.Visible = true;
            loading.Visible = false;
        }
        catch (Exception error)
        {
            if (!IsDisposed)
                loading.Text = error is WebView2RuntimeNotFoundException
                    ? "Install the Microsoft Edge WebView2 Runtime, then reopen this project."
                    : error.Message;
        }
    }

    private bool IsProjectPage(string candidate) => address is Uri root &&
        Uri.TryCreate(candidate, UriKind.Absolute, out Uri? url) &&
        url.Scheme == root.Scheme && url.Host == root.Host && url.Port == root.Port &&
        url.AbsolutePath.StartsWith(root.AbsolutePath, StringComparison.Ordinal);

    public async Task<bool> HasUnsavedAudio()
    {
        var web = page.CoreWebView2;
        if (web is null)
            return false;
        try
        {
            string result = await web.ExecuteScriptAsync("typeof signature === 'function' && signature() !== savedSignature");
            return result == "true";
        }
        catch (InvalidOperationException)
        {
            return false;
        }
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing && project is not null)
        {
            app.CloseAudio(project);
            project = null;
        }
        base.Dispose(disposing);
    }
}
