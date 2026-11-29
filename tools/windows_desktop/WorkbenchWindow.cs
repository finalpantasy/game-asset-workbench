using System.Diagnostics;

namespace Gaw.Workbench;

internal enum WorkspaceKind { Audio, Texture, Model, Scene }

internal sealed record WorkspaceRequest(WorkspaceKind Kind, string Path, string? Label = null, string? Session = null)
{
    public string Title => Label ?? Kind + " · " + System.IO.Path.GetFileName(System.IO.Path.TrimEndingDirectorySeparator(Path));

    public static WorkspaceRequest FromSong(string path)
    {
        var song = new FileInfo(path);
        DirectoryInfo? folder = song.Directory;
        DirectoryInfo? sessions = folder?.Parent;
        DirectoryInfo? project = sessions?.Parent;
        if (!song.Exists || song.Name != "mix-session.json" || sessions?.Name != "sessions" ||
            folder is null || project is null)
            throw new ArgumentException("Choose a mix-session.json from the audio project's sessions folder.");
        return new WorkspaceRequest(WorkspaceKind.Audio, project.FullName, folder.Name, folder.Name);
    }
}

internal sealed class WorkbenchApp : ApplicationContext
{
    private readonly List<WorkbenchWindow> windows = [];
    private readonly Dictionary<string, AudioProject> projects = new(StringComparer.OrdinalIgnoreCase);

    public WorkbenchApp(IReadOnlyList<WorkspaceRequest> requests)
    {
        WorkbenchWindow window = NewWindow();
        if (requests.Count > 0)
            _ = window.OpenAll(requests);
    }

    public WorkbenchWindow NewWindow(WorkbenchWindow? dockTarget = null, Point? dropPoint = null)
    {
        var window = new WorkbenchWindow(this, dockTarget);
        if (dropPoint is Point point)
            window.PlaceAtDrop(point);
        windows.Add(window);
        window.FormClosed += (_, _) =>
        {
            windows.Remove(window);
            if (windows.Count == 0)
                ExitThread();
        };
        window.Show();
        return window;
    }

    public WorkbenchWindow? OtherWindow(WorkbenchWindow current) =>
        windows.FirstOrDefault(window => window != current && !window.IsDisposed);

    public WorkbenchWindow? WindowAt(Point location, WorkbenchWindow current) =>
        windows.LastOrDefault(window => window != current && window.Visible &&
                               window.WindowState != FormWindowState.Minimized && window.Bounds.Contains(location));

    public AudioProject OpenAudio(string folder)
    {
        folder = Path.TrimEndingDirectorySeparator(Path.GetFullPath(folder));
        if (!projects.TryGetValue(folder, out AudioProject? project))
        {
            project = new AudioProject(folder);
            projects.Add(folder, project);
        }
        project.Owners++;
        return project;
    }

    public void CloseAudio(AudioProject project)
    {
        if (--project.Owners > 0)
            return;
        projects.Remove(project.Folder);
        project.Close();
    }
}

internal interface IWorkspace
{
    Task Open();
    Task<bool> HasUnsavedAudio() => Task.FromResult(false);
}

internal sealed class WorkspaceTab : TabPage
{
    public WorkspaceTab(WorkspaceRequest request, Control view)
    {
        Request = request;
        View = (IWorkspace)view;
        Text = request.Title;
        ToolTipText = request.Path;
        view.Dock = DockStyle.Fill;
        Controls.Add(view);
    }

    public WorkspaceRequest Request { get; }
    public IWorkspace View { get; }
}

internal sealed class WorkbenchWindow : Form
{
    private readonly WorkbenchApp app;
    private readonly WorkbenchWindow? dockTarget;
    private readonly TabControl tabs = new() { Dock = DockStyle.Fill, ShowToolTips = true, Visible = false, Name = "Workspaces" };
    private readonly FlowLayoutPanel welcome = new() { Dock = DockStyle.Fill, AutoScroll = true, Padding = new Padding(22),
        FlowDirection = FlowDirection.TopDown, WrapContents = false, BackColor = Color.FromArgb(17, 21, 29) };
    private readonly ToolStripMenuItem detach = new("Detach workspace");
    private readonly ToolStripMenuItem redock = new("Dock workspace");
    private readonly ToolStripMenuItem close = new("Close workspace");
    private WorkspaceTab? dragged;
    private Point dragStart;
    private bool closingApproved;

    public WorkbenchWindow(WorkbenchApp app, WorkbenchWindow? dockTarget)
    {
        this.app = app;
        this.dockTarget = dockTarget;
        Text = "Game Asset Workbench";
        Width = 1440;
        Height = 940;
        MinimumSize = new Size(620, 450);
        StartPosition = FormStartPosition.WindowsDefaultLocation;
        Icon = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath!);

        var menu = new MenuStrip();
        var file = new ToolStripMenuItem("File");
        file.DropDownItems.Add(Item("Open audio project…", PickAudio, Keys.Control | Keys.Shift | Keys.A));
        file.DropDownItems.Add(Item("Open saved songs…", PickSongs));
        file.DropDownItems.Add(Item("Open textures…", () => PickFiles(WorkspaceKind.Texture), Keys.Control | Keys.Shift | Keys.T));
        file.DropDownItems.Add(Item("Open models…", () => PickFiles(WorkspaceKind.Model), Keys.Control | Keys.O));
        file.DropDownItems.Add(Item("Open scene patch…", () => PickFiles(WorkspaceKind.Scene)));
        file.DropDownItems.Add(new ToolStripSeparator());
        file.DropDownItems.Add(Item("Show workspace folder", ShowWorkspaceFolder));
        file.DropDownItems.Add(close);
        close.ShortcutKeys = Keys.Control | Keys.W;
        close.Click += async (_, _) => await CloseWorkspace();
        var window = new ToolStripMenuItem("Window");
        window.DropDownItems.Add(Item("New window", () => app.NewWindow(), Keys.Control | Keys.N));
        window.DropDownItems.Add(detach);
        window.DropDownItems.Add(redock);
        window.DropDownOpening += (_, _) => UpdateLayout();
        detach.ShortcutKeys = Keys.Control | Keys.Shift | Keys.D;
        detach.Click += (_, _) => MoveWorkspace(tabs.SelectedTab as WorkspaceTab, null);
        redock.Click += (_, _) =>
        {
            WorkbenchWindow? destination = DockTarget;
            if (destination is not null)
                MoveWorkspace(tabs.SelectedTab as WorkspaceTab, destination);
        };
        menu.Items.AddRange(new ToolStripItem[] { file, window });
        MainMenuStrip = menu;

        welcome.Controls.Add(new Label { Text = "Game Asset Workbench", AutoSize = true,
            Font = new Font(Font.FontFamily, 23, FontStyle.Bold), ForeColor = Color.White, Margin = new Padding(3, 4, 0, 18) });
        AddWelcomeButton("Open audio project", PickAudio);
        AddWelcomeButton("Open saved songs", PickSongs);
        AddWelcomeButton("Open last audio project", () => _ = OpenAll([new(WorkspaceKind.Audio, Program.LastAudioProject())]));
        AddWelcomeButton("Open textures", () => PickFiles(WorkspaceKind.Texture));
        AddWelcomeButton("Open models", () => PickFiles(WorkspaceKind.Model));
        AddWelcomeButton("Open scene patch", () => PickFiles(WorkspaceKind.Scene));
        Controls.Add(tabs);
        Controls.Add(welcome);
        Controls.Add(menu);

        tabs.SelectedIndexChanged += (_, _) => UpdateLayout();
        tabs.MouseDown += StartDrag;
        tabs.MouseMove += ShowDrag;
        tabs.MouseUp += DropWorkspace;
        tabs.MouseCaptureChanged += (_, _) => { if (tabs.Capture == false) { dragged = null; tabs.Cursor = Cursors.Default; } };
        FormClosing += CheckWindowClose;
        UpdateLayout();
    }

    private static ToolStripMenuItem Item(string name, Action action, Keys shortcut = Keys.None)
    {
        var item = new ToolStripMenuItem(name) { ShortcutKeys = shortcut };
        item.Click += (_, _) => action();
        return item;
    }

    private void AddWelcomeButton(string text, Action action)
    {
        var button = new Button { Text = text, AutoSize = true, MinimumSize = new Size(220, 39),
            TextAlign = ContentAlignment.MiddleLeft, FlatStyle = FlatStyle.Flat,
            BackColor = Color.FromArgb(38, 52, 70), ForeColor = Color.White };
        button.Click += (_, _) => action();
        welcome.Controls.Add(button);
    }

    private void PickAudio()
    {
        using var picker = new FolderBrowserDialog { Description = "Open an audio project",
            SelectedPath = Program.LastAudioProject(), ShowNewFolderButton = true };
        if (picker.ShowDialog(this) == DialogResult.OK)
            _ = OpenAll([new(WorkspaceKind.Audio, picker.SelectedPath)]);
    }

    private void PickFiles(WorkspaceKind kind)
    {
        using var picker = new OpenFileDialog
        {
            Multiselect = true,
            Title = kind == WorkspaceKind.Model ? "Open models" : "Open PNG images",
            Filter = kind == WorkspaceKind.Model ? "GLB models (*.glb)|*.glb" : "PNG images (*.png)|*.png",
            CheckFileExists = true
        };
        if (picker.ShowDialog(this) == DialogResult.OK)
            _ = OpenAll(picker.FileNames.Select(path => new WorkspaceRequest(kind, path)));
    }

    private void PickSongs()
    {
        using var picker = new OpenFileDialog { Title = "Open saved songs", Multiselect = true,
            InitialDirectory = Program.LastAudioProject(), Filter = "GAW mix session (mix-session.json)|mix-session.json" };
        if (picker.ShowDialog(this) != DialogResult.OK)
            return;
        try { _ = OpenAll(picker.FileNames.Select(WorkspaceRequest.FromSong).ToArray()); }
        catch (ArgumentException error)
        {
            MessageBox.Show(this, error.Message, "Open saved songs", MessageBoxButtons.OK, MessageBoxIcon.Error);
        }
    }

    public async Task OpenAll(IEnumerable<WorkspaceRequest> requests)
    {
        foreach (WorkspaceRequest request in requests)
        {
            if (IsDisposed)
                return;
            Control view = request.Kind == WorkspaceKind.Audio
                ? new AudioWorkspace(app, request.Path, song: request.Session)
                : new NativeViewer(request);
            var tab = new WorkspaceTab(request, view);
            AddWorkspace(tab);
            await tab.View.Open();
        }
    }

    public async Task OpenAudioView(string folder, Uri location)
    {
        string title = location.AbsolutePath.EndsWith("/cue-workshop", StringComparison.Ordinal)
            ? "Cue Workshop" : "Audio review";
        var tab = new WorkspaceTab(new(WorkspaceKind.Audio, folder, title), new AudioWorkspace(app, folder, location));
        AddWorkspace(tab);
        await tab.View.Open();
    }

    private void AddWorkspace(WorkspaceTab tab)
    {
        tabs.TabPages.Add(tab);
        tabs.SelectedTab = tab;
        UpdateLayout();
    }

    internal void UpdateLayout()
    {
        bool hasWorkspace = tabs.TabPages.Count > 0;
        tabs.Visible = hasWorkspace;
        welcome.Visible = !hasWorkspace;
        detach.Enabled = close.Enabled = tabs.SelectedTab is WorkspaceTab;
        redock.Enabled = detach.Enabled && DockTarget is not null;
        Text = tabs.SelectedTab is WorkspaceTab tab ? tab.Text + " — Game Asset Workbench" : "Game Asset Workbench";
    }

    private WorkbenchWindow? DockTarget =>
        dockTarget is { IsDisposed: false } ? dockTarget : app.OtherWindow(this);

    internal void PlaceAtDrop(Point point)
    {
        Rectangle area = Screen.FromPoint(point).WorkingArea;
        StartPosition = FormStartPosition.Manual;
        Size = new Size(Math.Min(Width, area.Width), Math.Min(Height, area.Height));
        Location = new Point(
            Math.Clamp(point.X - 32, area.Left, Math.Max(area.Left, area.Right - Width)),
            Math.Clamp(point.Y - 48, area.Top, Math.Max(area.Top, area.Bottom - Height)));
    }

    private void MoveWorkspace(WorkspaceTab? workspace, WorkbenchWindow? destination, Point? dropPoint = null)
    {
        if (workspace is null || destination == this)
            return;
        destination ??= app.NewWindow(this, dropPoint);
        tabs.TabPages.Remove(workspace);
        destination.AddWorkspace(workspace);
        UpdateLayout();
        destination.Activate();
        if (dockTarget is not null && tabs.TabPages.Count == 0)
            Close();
    }

    private void StartDrag(object? sender, MouseEventArgs e)
    {
        if (e.Button != MouseButtons.Left)
            return;
        for (int index = 0; index < tabs.TabCount; index++)
        {
            if (!tabs.GetTabRect(index).Contains(e.Location))
                continue;
            dragged = tabs.TabPages[index] as WorkspaceTab;
            dragStart = e.Location;
            tabs.Capture = true;
            break;
        }
    }

    private void ShowDrag(object? sender, MouseEventArgs e)
    {
        if (dragged is not null)
            tabs.Cursor = DragFar(e.Location) && !Bounds.Contains(tabs.PointToScreen(e.Location)) ? Cursors.SizeAll : Cursors.Default;
    }

    private bool DragFar(Point end) => Math.Abs(end.X - dragStart.X) > SystemInformation.DragSize.Width ||
                                        Math.Abs(end.Y - dragStart.Y) > SystemInformation.DragSize.Height;

    private void DropWorkspace(object? sender, MouseEventArgs e)
    {
        WorkspaceTab? workspace = dragged;
        dragged = null;
        tabs.Capture = false;
        tabs.Cursor = Cursors.Default;
        Point screen = tabs.PointToScreen(e.Location);
        if (workspace is not null && DragFar(e.Location) && !Bounds.Contains(screen))
            MoveWorkspace(workspace, app.WindowAt(screen, this), screen);
    }

    private void ShowWorkspaceFolder()
    {
        if (tabs.SelectedTab is WorkspaceTab tab)
        {
            string? path = tab.Request.Kind == WorkspaceKind.Audio ? tab.Request.Path : Path.GetDirectoryName(tab.Request.Path);
            if (path is not null && Directory.Exists(path))
                Process.Start(new ProcessStartInfo(path) { UseShellExecute = true });
        }
    }

    private async Task CloseWorkspace()
    {
        if (tabs.SelectedTab is not WorkspaceTab workspace || !await CanClose(workspace))
            return;
        tabs.TabPages.Remove(workspace);
        workspace.Dispose();
        UpdateLayout();
    }

    private async Task<bool> CanClose(WorkspaceTab workspace) => !await workspace.View.HasUnsavedAudio() ||
        MessageBox.Show(this, $"Close {workspace.Text} and discard its unsaved audio edits?",
                        "Unsaved audio edits", MessageBoxButtons.YesNo, MessageBoxIcon.Warning) == DialogResult.Yes;

    private async void CheckWindowClose(object? sender, FormClosingEventArgs e)
    {
        if (closingApproved || tabs.TabPages.Count == 0 || e.CloseReason == CloseReason.WindowsShutDown)
            return;
        e.Cancel = true;
        foreach (WorkspaceTab workspace in tabs.TabPages.OfType<WorkspaceTab>().ToArray())
        {
            if (!await CanClose(workspace))
                return;
        }
        closingApproved = true;
        BeginInvoke((Action)Close);
    }
}
