using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

namespace Gaw.Workbench;

internal sealed class NativeViewer : UserControl, IWorkspace
{
    private static readonly TimeSpan StartupTimeout = TimeSpan.FromSeconds(40);
    private readonly CancellationTokenSource stop = new();
    private readonly WorkspaceRequest request;
    private readonly Panel host = new() { Dock = DockStyle.Fill };
    private readonly Label status = new() { Text = "Opening editor…", Dock = DockStyle.Fill,
        TextAlign = ContentAlignment.MiddleCenter, ForeColor = Color.Gainsboro, BackColor = Color.FromArgb(17, 21, 29) };
    private Process? child;
    private nint editor;

    public NativeViewer(WorkspaceRequest request)
    {
        this.request = request;
        Controls.Add(host);
        Controls.Add(status);
        host.Resize += (_, _) => ResizeEditor();
        host.HandleCreated += (_, _) => { if (editor != 0 && NativeWindow.Exists(editor)) Attach(); };
    }

    public async Task Open()
    {
        try
        {
            if (!File.Exists(request.Path))
                throw new FileNotFoundException("Choose an existing source file.", request.Path);
            string gaw = Path.Combine(AppContext.BaseDirectory, "gaw.exe");
            if (!File.Exists(gaw))
                throw new FileNotFoundException("The full Windows download must be extracted beside the Workbench executable.");
            var command = new ProcessStartInfo(gaw)
            {
                WorkingDirectory = Path.GetDirectoryName(request.Path)!,
                UseShellExecute = false, CreateNoWindow = true, RedirectStandardError = true
            };
            string[] arguments = request.Kind switch
            {
                WorkspaceKind.Texture => ["view", "--page", "texture-paint", "--paint-source", request.Path],
                WorkspaceKind.Scene => ["view", "--page", "scene-patch", "--patch-source", request.Path],
                WorkspaceKind.Model => ["view", "--page", "inspect", request.Path],
                _ => throw new ArgumentException("Choose a texture, scene, or model.")
            };
            foreach (string argument in arguments)
                command.ArgumentList.Add(argument);
            child = Process.Start(command) ?? throw new InvalidOperationException("Could not start the GAW editor.");
            child.PriorityClass = ProcessPriorityClass.BelowNormal;
            Task<string> errors = child.StandardError.ReadToEndAsync();
            int pid = child.Id;
            var elapsed = Stopwatch.StartNew();
            while (elapsed.Elapsed < StartupTimeout && !child.HasExited)
            {
                nint found = NativeWindow.FindEditor(pid);
                if (found != 0)
                {
                    editor = found;
                    Attach();
                    status.Visible = false;
                    return;
                }
                await Task.Delay(125, stop.Token);
            }
            string detail = child.HasExited ? (await errors).Trim() : "";
            throw new InvalidOperationException(detail.Length > 0 ? detail : "The GAW editor did not open.");
        }
        catch (Exception error)
        {
            if (!IsDisposed)
            {
                status.Text = error.Message;
                StopEditor();
            }
        }
    }

    private void Attach()
    {
        NativeWindow.Attach(editor, host.Handle);
        ResizeEditor();
    }

    private void ResizeEditor()
    {
        if (editor != 0 && host.ClientSize.Width > 0 && host.ClientSize.Height > 0)
            NativeWindow.Resize(editor, host.ClientSize);
    }

    private void StopEditor()
    {
        if (child is Process process)
        {
            child = null;
            editor = 0;
            StudioServer.Stop(process);
        }
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing)
        {
            stop.Cancel();
            StopEditor();
        }
        base.Dispose(disposing);
    }
}

internal static class NativeWindow
{
    private const int Style = -16;
    private const int Child = 0x40000000;
    private const int TopLevelStyles = unchecked((int)0x80CF0000);
    private const uint Fit = 0x0004 | 0x0010 | 0x0020 | 0x0040;

    private delegate bool VisitWindow(nint window, nint data);

    [DllImport("user32.dll")]
    private static extern bool EnumWindows(VisitWindow callback, nint data);

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(nint window, out uint pid);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetWindowText(nint window, StringBuilder title, int count);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern nint SetParent(nint window, nint parent);

    [DllImport("user32.dll")]
    private static extern nint GetParent(nint window);

    [DllImport("user32.dll", EntryPoint = "GetWindowLongW")]
    private static extern int GetWindowLong(nint window, int index);

    [DllImport("user32.dll", EntryPoint = "SetWindowLongW", SetLastError = true)]
    private static extern int SetWindowLong(nint window, int index, int value);

    [DllImport("user32.dll")]
    private static extern bool SetWindowPos(nint window, nint insertAfter, int x, int y, int cx, int cy, uint flags);

    [DllImport("user32.dll", EntryPoint = "IsWindow")]
    public static extern bool Exists(nint window);

    public static nint FindEditor(int pid)
    {
        nint result = 0;
        EnumWindows((window, _) =>
        {
            GetWindowThreadProcessId(window, out uint owner);
            if (owner != pid)
                return true;
            var title = new StringBuilder(96);
            GetWindowText(window, title, title.Capacity);
            if (!title.ToString().StartsWith("GAW", StringComparison.Ordinal))
                return true;
            result = window;
            return false;
        }, 0);
        return result;
    }

    public static void Attach(nint window, nint parent)
    {
        if (GetParent(window) == parent)
            return;
        int style = GetWindowLong(window, Style);
        if (SetWindowLong(window, Style, (style & ~TopLevelStyles) | Child) == 0 && Marshal.GetLastPInvokeError() != 0)
            throw new Win32Exception(Marshal.GetLastPInvokeError());
        if (SetParent(window, parent) == 0 && Marshal.GetLastPInvokeError() != 0)
            throw new Win32Exception(Marshal.GetLastPInvokeError());
    }

    public static void Resize(nint window, Size size) =>
        SetWindowPos(window, 0, 0, 0, size.Width, size.Height, Fit);
}
